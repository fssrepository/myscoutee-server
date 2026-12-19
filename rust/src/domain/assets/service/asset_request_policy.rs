use super::{
    asset_document::input_text,
    asset_requests::{
        asset_requests, deduplicate_requests, deleted_request, request_id, request_kind,
    },
    asset_tickets::text,
    assets::{AssetAudience, borrow_window, request_booking},
};
use crate::domain::{
    access::security::member_policy_facts::event_member_allowed,
    payments::service::{payment::PaymentError, payment_asset_booking::AssetPayments},
};
use axum::http::StatusCode;
use mongodb::{
    Database,
    bson::{Bson, Document},
    error::Result,
};
use myscoutee_base::{
    common::{distinct_ids, util::sortable_date},
    domain::{access::access_control::allows, accounts::profile_strings},
};
use std::collections::{HashMap, HashSet};

fn requests_by_id(asset: &Document) -> HashMap<String, &Document> {
    asset_requests(asset)
        .map(|row| (request_id(row), row))
        .filter(|(id, _)| !id.is_empty())
        .collect()
}

pub(super) fn preserve_request_audits(before: &Document, patch: &mut Document, full: bool) {
    let mut next: Vec<_> = asset_requests(patch).cloned().collect();
    let ids: HashSet<_> = next.iter().map(request_id).collect();
    for r in asset_requests(before) {
        if ids.contains(&request_id(r)) {
            continue;
        }
        let mut row = r.clone();
        if !deleted_request(r) {
            row.insert("status", "D");
        }
        next.push(row);
    }
    let rows = deduplicate_requests(next);
    if full {
        patch.insert("requests", rows);
        return;
    }
    // A request-only edit keeps the ordering of pre-existing requests.
    let mut by_id: HashMap<_, _> = rows.iter().map(|r| (request_id(r), r)).collect();
    let merged: Vec<_> = asset_requests(before)
        .chain(rows.iter())
        .filter_map(|r| by_id.remove(&request_id(r)).cloned())
        .collect();
    patch.insert("requests", merged);
}

pub(super) fn accepted_policies(asset: &Document, booking: &Document) -> bool {
    if asset.get_bool("policiesEnabled") != Ok(true) {
        return true;
    }
    let accepted = distinct_ids(
        profile_strings(booking, "acceptedPolicyIds")
            .iter()
            .map(String::as_str),
    );
    asset
        .get_array("policies")
        .into_iter()
        .flatten()
        .filter_map(Bson::as_document)
        .all(|row| row.get_bool("required") == Ok(false) || accepted.contains(&request_id(row)))
}

async fn within_window(db: &Database, b: &Document) -> Result<bool> {
    let Some(w) = borrow_window(db, text(b, "eventId"), text(b, "subEventId")).await? else {
        return Ok(false);
    };
    let start = sortable_date(text(b, "startAtIso"));
    let end = sortable_date(text(b, "endAtIso"));
    let from = sortable_date(input_text(&w.start_at_iso));
    let to = sortable_date(input_text(&w.end_at_iso));
    Ok(![start, end, from, to].contains(&0)
        && from / 60000 <= start / 60000
        && start / 60000 < end / 60000
        && end / 60000 <= to / 60000)
}

fn same_request(a: &Document, b: &Document) -> bool {
    let booking = |row: &Document| row.get_document("booking").ok().map(request_booking);
    [
        "userId",
        "name",
        "initials",
        "gender",
        "status",
        "note",
        "requestKind",
        "requestedAtIso",
    ]
    .iter()
    .all(|key| text(a, key) == text(b, key))
        && booking(a) == booking(b)
}

struct RequestPolicies<'a> {
    db: &'a Database,
    user: &'a Document,
    asset: &'a Document,
    full: bool,
    manage: bool,
}

impl RequestPolicies<'_> {
    async fn check(&self, key: &str, uid: &str) -> Result<bool> {
        if uid.is_empty() {
            return Ok(false);
        }
        allows(
            self.db,
            key,
            text(self.user, "userId"),
            uid,
            text(self.asset, "assetId"),
            &[("actorCanManageAsset", self.manage)],
        )
        .await
    }
    async fn allows(&self, previous: Option<&Document>, next: Option<&Document>) -> Result<bool> {
        let borrow = |row: &Document| request_kind(text(row, "requestKind")) == "borrow";
        if !previous.is_some_and(borrow) && !next.is_some_and(borrow) {
            return Ok(self.full);
        }
        let empty = Document::new();
        let old = previous.unwrap_or(&empty);
        let (prior_user, actor) = (text(old, "userId"), text(self.user, "userId"));
        if previous.is_some() && !self.full && next.is_some_and(|r| text(r, "userId") != prior_user)
        {
            return Ok(false);
        }
        if next.is_none() || previous.is_some() && next.is_some_and(deleted_request) {
            if deleted_request(old) {
                return Ok(false);
            }
            if text(old, "status") != "accepted"
                && self.check("asset.borrow.reject", prior_user).await?
            {
                return Ok(true);
            }
            return self.check("asset.borrow.cancel", prior_user).await;
        }
        let row = next.unwrap_or(&empty);
        let uid = text(row, "userId");
        let booking = row.get_document("booking").unwrap_or(&empty);
        if uid.is_empty()
            || deleted_request(old)
            || deleted_request(row)
            || !accepted_policies(self.asset, booking)
        {
            return Ok(false);
        }
        let accepted = text(row, "status") == "accepted";
        if text(old, "status") == "accepted" {
            return Ok(accepted && self.full);
        }
        if accepted {
            let ok = self.check("asset.borrow.approve", uid).await?;
            if !ok || previous.is_some() {
                return Ok(ok);
            }
        } else if actor != uid
            || !event_member_allowed(
                self.db,
                "asset.borrow.request",
                text(booking, "eventId"),
                self.user,
            )
            .await?
        {
            return Ok(false);
        }
        within_window(self.db, booking).await
    }
}

pub(super) async fn allow_request_changes(
    db: &Database,
    user: &Document,
    before: &Document,
    patch: &Document,
    full: bool,
) -> Result<bool> {
    if before.is_empty() {
        return Ok(full);
    }
    let mut prior = requests_by_id(before);
    let after = requests_by_id(patch);
    let mut changes = vec![];
    for (id, next) in after {
        let old = prior.remove(&id);
        if !old.is_some_and(|r| same_request(r, next)) {
            changes.push((old, Some(next)));
        }
    }
    changes.extend(prior.into_values().map(|old| (Some(old), None)));
    if changes.is_empty() {
        return Ok(full);
    }
    let actor = text(user, "userId");
    let audience = AssetAudience::load(db, std::slice::from_ref(before), actor).await?;
    let rules = RequestPolicies {
        db,
        user,
        asset: before,
        full,
        manage: audience.can_manage(before, actor),
    };
    for (old, next) in changes {
        if !rules.allows(old, next).await? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn policy(asset: &Document) -> Option<&Bson> {
    asset
        .get_document("pricing")
        .ok()?
        .get("cancellationPolicy")
}
pub(super) fn payment_status(err: PaymentError) -> StatusCode {
    match err {
        PaymentError::Status(s) | PaymentError::ProviderChanged(s, _) => s,
    }
}
pub(super) async fn request_payments(
    db: &Database,
    before: &Document,
    patch: &Document,
    deferred: Option<String>,
) -> std::result::Result<AssetPayments, StatusCode> {
    let next_policy = if patch.contains_key("pricing") {
        policy(patch)
    } else {
        policy(before)
    };
    let old_policy = if before.get_document("pricing").is_ok() {
        policy(before)
    } else {
        next_policy
    };
    let id = text(if before.is_empty() { patch } else { before }, "assetId");
    let mut changes = AssetPayments::default();
    let mut prior = requests_by_id(before);
    if let Some(key) = deferred {
        prior.remove(&key);
    }
    for next in asset_requests(patch).filter(|r| !deleted_request(r)) {
        let old = prior
            .remove(&request_id(next))
            .filter(|r| !deleted_request(r));
        changes
            .prepare(db, id, old, Some(next), old_policy, next_policy)
            .await
            .map_err(payment_status)?;
    }
    for old in prior.into_values().filter(|r| !deleted_request(r)) {
        changes
            .prepare(db, id, Some(old), None, old_policy, next_policy)
            .await
            .map_err(payment_status)?;
    }
    Ok(changes)
}
