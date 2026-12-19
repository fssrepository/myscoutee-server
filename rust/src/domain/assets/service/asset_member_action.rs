use super::{
    asset_document::persist_asset,
    asset_document::{input_text, normalized_requests},
    asset_member_notifications::assignment_notices,
    asset_request_policy::{
        accepted_policies, allow_request_changes, payment_status, request_payments,
    },
    asset_requests::{
        asset_requests, booking_scope, deleted_request, member_requests_patch, request_id,
        request_kind, request_profiles, sync_asset_request_projection,
    },
    asset_scoped_members::ScopedAssetChange,
    asset_tickets::{optional, text},
    assets::asset_number,
};
use crate::{
    common::dto::shared_dtos::ActivitySubEventAssetRemovalRequest,
    domain::{
        accounts::service::user_activity_counters::refresh_asset_counters,
        affinity::service::affinity_recompute_task::asset_requests_changed,
        assets::dto::assets_dtos::{AssetMemberStatusChange, AssetMemberStatusChangeRequest},
        events::service::{
            activities_resources::{remove_assignment, transfer_scoped_asset_manager},
            scoped_asset_members::manager,
        },
        payments::service::payment_asset_replacement::AssetPaymentReplacement,
    },
};
use axum::http::StatusCode;
use mongodb::{
    Database,
    bson::{Document, doc},
};
use myscoutee_base::{
    common::{distinct_ids, iso},
    domain::{access::access_control::allows, notifications::Outbox},
};
use time::OffsetDateTime;
const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;

pub(super) fn scoped_borrower(r: &Document, event: &str, stage: &str) -> bool {
    text(r, "status") == "accepted"
        && request_kind(text(r, "requestKind")) == "borrow"
        && booking_scope(r) == (event, stage)
}
fn change_assignment_amount(req: &mut Document, previous: &Document) {
    if let (Ok(b), Ok(old)) = (
        req.get_document_mut("booking"),
        previous.get_document("booking"),
    ) {
        b.insert(
            "previousTotalAmount",
            asset_number(old, "totalAmount").unwrap_or_default().max(0.),
        );
        if let Some(currency) = optional(text(old, "currency")) {
            b.insert("currency", currency);
        }
    }
}
fn replacement_request(req: &mut Document, session: &str, policies: Vec<String>) {
    if let Ok(b) = req.get_document_mut("booking") {
        if let Some(amount) = asset_number(b, "previousTotalAmount") {
            b.insert("totalAmount", amount.max(0.));
        }
        b.remove("previousTotalAmount");
        b.insert("acceptedPolicyIds", policies);
        b.insert("paymentSessionId", optional(session));
    }
}
async fn payment_totals(
    db: &Database,
    actor: &str,
) -> Result<Option<serde_json::Value>, StatusCode> {
    let Some(row) = db
        .collection::<Document>("users")
        .find_one(doc! {"userId":actor})
        .projection(doc! {"paymentSpentTotals":1,"paymentIncomeTotals":1,"paymentAllTotals":1})
        .await
        .map_err(|_| STORAGE)?
    else {
        return Ok(None);
    };
    let empty = Document::new();
    Ok(Some(
        serde_json::json!({"outgoing":row.get_document("paymentSpentTotals").unwrap_or(&empty),"incoming":row.get_document("paymentIncomeTotals").unwrap_or(&empty),"all":row.get_document("paymentAllTotals").unwrap_or(&empty)}),
    ))
}

pub async fn member_action(
    outbox: &Outbox<'_>,
    user: &Document,
    q: &AssetMemberStatusChangeRequest,
) -> Result<Option<(AssetMemberStatusChange, &'static str)>, StatusCode> {
    let db = outbox.db;
    let actor = text(user, "userId");
    let (id, event, sub) = (
        input_text(&q.asset_id),
        input_text(&q.event_id),
        input_text(&q.sub_event_id),
    );
    let action = input_text(&q.action).to_ascii_lowercase();
    if actor.is_empty() || actor != input_text(&q.actor_user_id) {
        return Err(StatusCode::FORBIDDEN);
    }
    if [id, event, sub].contains(&"") || !matches!(action.as_str(), "join" | "leave" | "take-over")
    {
        return Ok(None);
    }
    let Some(asset) = db
        .collection::<Document>("assets")
        .find_one(doc! {"assetId":id})
        .await
        .map_err(|_| STORAGE)?
    else {
        return Ok(None);
    };
    if text(&asset, "status") == "T" {
        return Ok(None);
    }
    let mut rows: Vec<_> = asset_requests(&asset).cloned().collect();
    let index = rows.iter().position(|r| {
        !deleted_request(r)
            && request_kind(text(r, "requestKind")) != "manual"
            && text(r, "userId") == actor
            && booking_scope(r) == (event, sub)
    });
    let prev = index.map(|i| {
        if text(&rows[i], "status") == "accepted" {
            "accepted"
        } else {
            "pending"
        }
    });
    let mut result = AssetMemberStatusChange {
        asset_id: id.into(),
        event_id: event.into(),
        sub_event_id: sub.into(),
        user_id: actor.into(),
        previous_status: prev.map(str::to_owned),
        status: prev.unwrap_or_default().into(),
        accepted_member_delta: 0,
        pending_member_delta: 0,
        resource_assignment_removed: false,
        payment_totals: None,
    };
    if action == "join" && index.is_some() {
        return Ok(Some((result, "")));
    }
    let manager = manager(db, id, event, sub).await.map_err(|_| STORAGE)?;
    let mut payment_request_id = String::new();
    let pending = asset.get_document("pendingAssignmentPayment").ok();
    let mut pair = None;
    let mut leaving_manager = false;
    let mut remaining = false;
    let mut deferred = None;
    match action.as_str() {
        "join" => {
            let Some(req) = normalized_requests(q.request.iter())?.into_iter().next() else {
                return Ok(None);
            };
            if text(&req, "userId") != actor
                || text(&req, "requestKind") != "borrow"
                || text(&req, "status") != "pending"
                || booking_scope(&req) != (event, sub)
            {
                return Ok(None);
            }
            let rid = request_id(&req);
            if rows.iter().any(|r| request_id(r) == rid) {
                return Ok(None);
            }
            rows.push(req);
            result.status = "pending".into();
            result.pending_member_delta = 1;
        }
        "leave" => {
            let Some(i) = index else { return Ok(None) };
            let prior = rows[i].clone();
            rows[i].insert("status", "D");
            result.status = "deleted".into();
            if prev == Some("accepted") {
                result.accepted_member_delta = -1
            } else {
                result.pending_member_delta = -1
            }
            leaving_manager = prev == Some("accepted") && actor == manager;
            if leaving_manager {
                for r in &mut rows {
                    if scoped_borrower(r, event, sub) && text(r, "userId") != actor {
                        remaining = true;
                        change_assignment_amount(r, &prior);
                    }
                }
                // A successor settles this payment when the assignment changes hands.
                if remaining {
                    deferred = Some(request_id(&prior));
                }
            }
        }
        "take-over" => {
            let Some(i) = index else { return Ok(None) };
            let from = input_text(&q.previous_manager_user_id);
            let policies = distinct_ids(q.accepted_policy_ids.iter().flatten().map(String::as_str));
            if !scoped_borrower(&rows[i], event, sub)
                || from.is_empty()
                || from == actor
                || !accepted_policies(&asset, &doc! {"acceptedPolicyIds":&policies})
            {
                return Ok(None);
            }
            if actor == manager && pending.is_none() {
                return Ok(Some((result, "")));
            }
            if manager != actor && manager != from {
                return Ok(None);
            }
            let Some(old) = rows
                .iter()
                .find(|r| {
                    deleted_request(r)
                        && request_kind(text(r, "requestKind")) == "borrow"
                        && text(r, "userId") == from
                        && booking_scope(r) == (event, sub)
                })
                .and_then(|r| r.get_document("booking").ok())
            else {
                return Ok(None);
            };
            let session = input_text(&q.payment_session_id);
            pair = AssetPaymentReplacement::validate(
                db,
                text(old, "paymentSessionId"),
                session,
                from,
                actor,
                id,
                event,
                sub,
            )
            .await
            .map_err(payment_status)?;
            payment_request_id = request_id(&rows[i]);
            replacement_request(&mut rows[i], session, policies);
        }
        _ => return Ok(None),
    }
    let owner = text(&asset, "ownerUserId").to_string();
    let profiles = request_profiles(db, &[actor]).await.map_err(|_| STORAGE)?;
    let patch = member_requests_patch(
        db,
        &asset,
        rows,
        profiles.get(actor),
        &iso(OffsetDateTime::now_utc()),
        actor,
    )
    .await
    .map_err(|_| STORAGE)?;
    let takeover = action == "take-over";
    if !takeover {
        let allowed = if remaining {
            allows(
                db,
                "asset.borrow.cancel",
                actor,
                actor,
                id,
                &[("actorCanManageAsset", true)],
            )
            .await
        } else {
            allow_request_changes(db, user, &asset, &patch, false).await
        }
        .map_err(|_| STORAGE)?;
        if !allowed {
            return Ok(None);
        }
    }
    use super::asset_lifecycle_work::update_asset_snapshot;
    let changes = request_payments(db, &asset, &patch, deferred).await?;
    let fresh = pending.is_none();
    let asset = if let Some(pair) = &pair {
        let intent = doc! {"eventId":event,"subEventId":sub,"requestId":payment_request_id,"predecessor":&pair.predecessor,"successor":&pair.successor};
        if let Some(stored) = pending {
            if intent.iter().any(|(k, v)| stored.get(k) != Some(v)) {
                return Err(StatusCode::CONFLICT);
            }
            asset
        } else {
            persist_asset(db, &asset, doc! {"pendingAssignmentPayment":intent}).await?
        }
    } else {
        if takeover && pending.is_some() {
            return Err(StatusCode::CONFLICT);
        }
        asset
    };
    if takeover
        && manager != actor
        && !transfer_scoped_asset_manager(db, event, sub, id, &manager, actor)
            .await
            .map_err(|_| STORAGE)?
    {
        if fresh
            && pair.is_some()
            && crate::domain::events::service::scoped_asset_members::manager(db, id, event, sub)
                .await
                .map_err(|_| STORAGE)?
                != actor
        {
            update_asset_snapshot(db, &asset, doc! {}, &["pendingAssignmentPayment"])
                .await
                .map_err(|_| STORAGE)?;
        }
        return Ok(None);
    }
    let save = async {
        let changes = if pair.is_some() {
            changes
                .apply(db, text(&asset, "title"), outbox.demo)
                .await
                .map_err(payment_status)?;
            None
        } else {
            Some(changes)
        };
        let mut saved = persist_asset(db, &asset, patch).await?;
        sync_asset_request_projection(db, &asset, &saved)
            .await
            .map_err(|_| STORAGE)?;
        if let Some(changes) = changes {
            changes
                .apply(db, text(&saved, "title"), outbox.demo)
                .await
                .map_err(payment_status)?;
        }
        if let Some(pair) = &pair {
            pair.complete(db, outbox.demo, actor, event, sub)
                .await
                .map_err(payment_status)?;
            saved = update_asset_snapshot(db, &saved, doc! {}, &["pendingAssignmentPayment"])
                .await
                .map_err(|_| STORAGE)?
                .ok_or(StatusCode::CONFLICT)?;
        }
        Ok::<_, StatusCode>(saved)
    }
    .await;
    let saved = match save {
        Ok(saved) => saved,
        Err(status) => {
            // Do not reverse ownership after an indeterminate provider or database reply.
            if takeover && pair.is_none() && !status.is_server_error() {
                transfer_scoped_asset_manager(db, event, sub, id, actor, &manager)
                    .await
                    .map_err(|_| STORAGE)?;
            }
            return Err(status);
        }
    };
    let key = if takeover {
        assignment_notices(
            db,
            outbox,
            &saved,
            event,
            sub,
            input_text(&q.previous_manager_user_id),
            actor,
            pair.as_ref()
                .map(|p| p.predecessor.as_str())
                .unwrap_or_default(),
        )
        .await?;
        "asset.assignment.taken-over"
    } else {
        let change = ScopedAssetChange {
            before: asset,
            after: saved,
        };
        change.notify(db, event, sub, actor, outbox).await?;
        if remaining {
            assignment_notices(db, outbox, &change.after, event, sub, actor, "", "").await?;
        }
        "asset.requests.changed"
    };
    asset_requests_changed(db, id, actor)
        .await
        .map_err(|_| STORAGE)?;
    refresh_asset_counters(db, &owner)
        .await
        .map_err(|_| STORAGE)?;
    if leaving_manager && !remaining {
        result.resource_assignment_removed = remove_assignment(
            db,
            user,
            ActivitySubEventAssetRemovalRequest {
                owner_id: event.into(),
                sub_event_id: sub.into(),
                asset_id: id.into(),
                ..Default::default()
            },
            outbox,
        )
        .await
        .map_err(|_| STORAGE)?
        .is_some();
    }
    if takeover {
        result.payment_totals = payment_totals(db, actor).await?;
    }
    Ok(Some((result, key)))
}
