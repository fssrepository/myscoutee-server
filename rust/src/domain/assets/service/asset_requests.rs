use super::asset_tickets::text;
use crate::domain::{
    accounts::service::user_activity_counters::refresh_asset_counters,
    affinity::service::affinity_recompute_task::asset_requests_changed,
    events::service::activities_resources as events,
};
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
    error::Result,
    options::{DeleteManyModel, ReplaceOneModel, WriteModel},
};
use myscoutee_base::{
    common::{first_non_blank, iso},
    domain::accounts::{count, profile_strings},
};
use std::collections::{HashMap, HashSet};
use time::OffsetDateTime;

pub(super) fn asset_requests(asset: &Document) -> impl Iterator<Item = &Document> {
    asset
        .get_array("requests")
        .into_iter()
        .flatten()
        .filter_map(Bson::as_document)
}
pub(super) fn request_id(row: &Document) -> String {
    row.get_object_id("_id")
        .map(|id| id.to_hex())
        .unwrap_or_else(|_| {
            first_non_blank([text(row, "_id"), text(row, "id")])
                .unwrap_or_default()
                .into()
        })
}

// Maintain the request documents used by membership and booking queries.
pub(super) async fn project_asset_requests(
    db: &Database,
    before: &Document,
    asset: &Document,
) -> Result<()> {
    let id = text(asset, "assetId");
    let owner = text(asset, "ownerUserId");
    if id.is_empty() || owner.is_empty() {
        return Ok(());
    }
    let collection = db.collection::<Document>("assetRequests");
    let old = text(before, "ownerUserId");
    if !old.is_empty() && old != owner {
        collection
            .delete_many(doc! {"assetId":id,"ownerUserId":old})
            .await?;
    }
    let mut scope = doc! {"assetId":id,"ownerUserId":owner};
    let mut rows = collection
        .find(scope.clone())
        .projection(doc! {"createdDate":1,"menuActions":1})
        .await?;
    let mut current = HashMap::new();
    while let Some(row) = rows.try_next().await? {
        current.insert(text(&row, "_id").to_owned(), row);
    }
    let mut stale: HashSet<_> = asset_requests(before)
        .map(request_id)
        .filter(|key| !key.is_empty())
        .map(|key| format!("{id}:request:{key}"))
        .collect();
    let now = iso(OffsetDateTime::now_utc());
    let updated = first_non_blank([text(asset, "updatedDate")]).unwrap_or(&now);
    let mut writes: Vec<WriteModel> = vec![];
    let empty = Document::new();
    for request in asset_requests(asset) {
        let key = request_id(request);
        if key.is_empty() {
            continue;
        }
        let pid = format!("{id}:request:{key}");
        stale.remove(&pid);
        let prior = current.get(&pid).unwrap_or(&empty);
        let mut menus = profile_strings(prior, "menuActions");
        if text(request, "note") == "Promoted to asset manager." {
            menus = vec!["revokeManager".into()]
        } else if menus.iter().any(|m| m == "revokeManager") {
            menus = vec!["makeManager".into()]
        }
        let created = first_non_blank([
            text(prior, "createdDate"),
            text(request, "requestedAtIso"),
            text(asset, "createdDate"),
        ])
        .unwrap_or(&now);
        let mut row = doc! {"_id":&pid,"requestId":key,"assetId":id,"ownerUserId":owner,"ownerKey":format!("asset:{id}"),"assetCapacity":count(asset,"capacityTotal").max(0) as i32,"booking":request.get("booking"),"menuActions":menus,"createdDate":created,"updatedDate":updated};
        for k in [
            "userId",
            "name",
            "initials",
            "gender",
            "status",
            "note",
            "requestKind",
            "requestedAtIso",
        ] {
            row.insert(k, text(request, k));
        }
        writes.push(
            ReplaceOneModel::builder()
                .namespace(collection.namespace())
                .filter(doc! {"_id":pid})
                .replacement(row)
                .upsert(true)
                .build()
                .into(),
        );
    }
    if !stale.is_empty() {
        scope.insert("_id", doc! {"$in":stale.into_iter().collect::<Vec<_>>()});
        writes.push(
            DeleteManyModel::builder()
                .namespace(collection.namespace())
                .filter(scope)
                .build()
                .into(),
        );
    }
    if !writes.is_empty() {
        db.client().bulk_write(writes).ordered(true).await?;
    }
    Ok(())
}

pub(super) fn removed_asset_member(member: &Document) -> bool {
    matches!(text(member, "status"), "removed" | "deleted")
}

pub(super) fn deleted_request(req: &Document) -> bool {
    let status = text(req, "status");
    status.eq_ignore_ascii_case("D") || status.eq_ignore_ascii_case("deleted")
}
pub(super) fn booking_scope(req: &Document) -> (&str, &str) {
    req.get_document("booking")
        .map(|b| (text(b, "eventId"), text(b, "subEventId")))
        .unwrap_or_default()
}

pub(super) async fn sync_asset_request_projection(
    db: &Database,
    before: &Document,
    asset: &Document,
) -> Result<()> {
    project_asset_requests(db, before, asset).await?;
    let id = text(asset, "assetId");
    let actor = text(asset, "updatedUser");
    let mut seen = HashSet::new();
    let scopes: Vec<_> = asset_requests(before)
        .chain(asset_requests(asset))
        .map(booking_scope)
        .filter(|&(owner, sub)| !owner.is_empty() && !sub.is_empty() && seen.insert((owner, sub)))
        .collect();
    let mut by_id = HashSet::new();
    let mut remaining = HashSet::new();
    for req in asset_requests(asset).filter(|r| !deleted_request(r)) {
        by_id.insert(request_id(req));
        let (owner, sub) = booking_scope(req);
        remaining.insert((owner, sub, text(req, "userId")));
    }
    for req in asset_requests(before) {
        if text(req, "requestKind") != "borrow"
            || text(req, "status") != "pending"
            || by_id.contains(&request_id(req))
        {
            continue;
        }
        let (owner, sub) = booking_scope(req);
        let borrower = text(req, "userId");
        if [owner, sub, borrower].contains(&"") || !remaining.insert((owner, sub, borrower)) {
            continue;
        }
        events::remove_cancelled_borrow_assignment(db, owner, sub, id, borrower, actor).await?;
    }
    for (owner, sub) in scopes {
        events::refresh_resource_metrics_for_scope(db, owner, sub, actor).await?;
    }
    Ok(())
}

pub(super) async fn save_asset_requests(
    db: &Database,
    current: &Document,
    patch: Document,
) -> Result<()> {
    let filter = doc! {"_id":current.get("_id"),"assetId":current.get("assetId"),"updatedDate":current.get("updatedDate")};
    if db
        .collection::<Document>("assets")
        .update_one(filter, doc! {"$set":&patch})
        .await?
        .matched_count
        == 0
    {
        return Err(mongodb::error::Error::custom(
            "asset requests changed concurrently",
        ));
    }
    let mut next = current.clone();
    next.extend(patch);
    sync_asset_request_projection(db, current, &next).await?;
    asset_requests_changed(db, text(&next, "assetId"), text(&next, "updatedUser")).await
}

async fn delete_asset_requests(
    db: &Database,
    ids: &[String],
    actor: &str,
    fallback: &str,
    now: &str,
    matches: impl Fn(&Document) -> bool,
) -> Result<Vec<String>> {
    let mut changed = Vec::new();
    let ids: Vec<_> = ids
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    if ids.is_empty() {
        return Ok(changed);
    }
    let stamp = if now.is_empty() {
        iso(OffsetDateTime::now_utc())
    } else {
        now.to_string()
    };
    let mut assets = db
        .collection::<Document>("assets")
        .find(doc! {"assetId":{"$in":ids}})
        .await?;
    while let Some(asset) = assets.try_next().await? {
        let mut updated = false;
        let mut requests = Vec::new();
        for mut req in asset_requests(&asset).cloned() {
            if !deleted_request(&req) && matches(&req) {
                req.insert("status", "D");
                updated = true;
            }
            requests.push(req);
        }
        if !updated {
            continue;
        }
        let owner = text(&asset, "ownerUserId");
        let patch = doc! {"requests":requests,"updatedDate":&stamp,"updatedUser":first_non_blank([actor,fallback,owner]).unwrap_or_default()};
        save_asset_requests(db, &asset, patch).await?;
        refresh_asset_counters(db, owner).await?;
        changed.push(text(&asset, "assetId").to_string());
    }
    Ok(changed)
}

pub async fn delete_event_assignment_requests(
    db: &Database,
    ids: &[String],
    users: &[String],
    event: &str,
    actor: &str,
    now: &str,
) -> Result<Vec<String>> {
    let users: HashSet<_> = users
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    if users.is_empty() || event.is_empty() {
        return Ok(Vec::new());
    }
    delete_asset_requests(db, ids, actor, "", now, |req| {
        let (owner, sub) = booking_scope(req);
        users.contains(text(req, "userId")) && events::authorization_event_id(owner, sub) == event
    })
    .await
}

pub async fn delete_assignment_scope_requests(
    db: &Database,
    asset_owner: &str,
    ids: &[String],
    owner: &str,
    sub: &str,
    actor: &str,
    now: &str,
) -> Result<()> {
    if [asset_owner, owner, sub].contains(&"") {
        return Ok(());
    }
    let parent = events::authorization_event_id(owner, sub);
    delete_asset_requests(db, ids, actor, asset_owner, now, |req| {
        let (booked, stage) = booking_scope(req);
        sub == stage && (owner == booked || !parent.is_empty() && parent == booked)
    })
    .await?;
    Ok(())
}

pub(super) fn request_kind(kind: &str) -> &str {
    match kind {
        "invite" | "manual" => kind,
        _ => "borrow",
    }
}

pub(super) fn deduplicate_requests(requests: Vec<Document>) -> Vec<Document> {
    let mut deleted = Vec::new();
    let mut active: Vec<Document> = Vec::new();
    let mut seen_deleted = HashMap::<String, usize>::new();
    let mut seen = HashMap::<String, usize>::new();
    for req in requests {
        let id = request_id(&req);
        if deleted_request(&req) {
            if id.is_empty() {
                continue;
            }
            if let Some(&i) = seen_deleted.get(&id) {
                deleted[i] = req;
            } else {
                seen_deleted.insert(id, deleted.len());
                deleted.push(req);
            }
            continue;
        }
        let key = if !id.is_empty() {
            format!("id:{id}")
        } else {
            let uid = text(&req, "userId");
            let (owner, sub) = booking_scope(&req);
            if ![uid, owner, sub].contains(&"") {
                let slot = req
                    .get_document("booking")
                    .map(|b| text(b, "slotKey"))
                    .unwrap_or_default();
                [
                    request_kind(text(&req, "requestKind")),
                    uid,
                    owner,
                    sub,
                    slot,
                ]
                .join(":")
            } else {
                format!("request:{uid}:{}", text(&req, "requestedAtIso"))
            }
        };
        if let Some(&i) = seen.get(&key) {
            if text(&active[i], "status") != "accepted" || text(&req, "status") == "accepted" {
                active[i] = req;
            }
        } else {
            seen.insert(key, active.len());
            active.push(req);
        }
    }
    deleted.extend(active);
    deleted
}

pub(super) fn member_request(
    member: &Document,
    previous: Option<&Document>,
    user: Option<&Document>,
    now: &str,
) -> Document {
    let uid = text(member, "userId");
    let id = previous
        .map(request_id)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let mut req = doc! {"_id":id,"userId":uid,"name":user.map(|u|text(u,"name")).unwrap_or(uid),"initials":user.map(|u|text(u,"initials").to_string()).unwrap_or_else(||myscoutee_base::common::util::initials(uid)),"gender":if user.is_some_and(|u|text(u,"gender")=="woman"){"woman"}else{"man"}};
    let (status, note) = if text(member, "status") == "pending" {
        ("pending", "Awaiting owner confirmation.")
    } else {
        ("accepted", "Approved and synced with the plan.")
    };
    req.insert("status", status);
    req.insert("note", note);
    let (kind, at) = if let Some(row) = previous {
        if let Ok(booking) = row.get_document("booking") {
            req.insert("booking", booking);
        }
        (
            request_kind(text(row, "requestKind")),
            text(row, "requestedAtIso"),
        )
    } else {
        let kind = if matches!(text(member, "requestKind"), "invite" | "waitlist-invite") {
            "invite"
        } else {
            "borrow"
        };
        (
            kind,
            first_non_blank([text(member, "actionAtIso"), now]).unwrap_or_default(),
        )
    };
    req.insert("requestKind", kind);
    if !at.is_empty() {
        req.insert("requestedAtIso", at);
    }
    req
}

pub(super) async fn request_profiles(
    db: &Database,
    ids: &[&str],
) -> Result<HashMap<String, Document>> {
    let mut users=db.collection::<Document>("users").find(doc!{"userId":{"$in":ids.to_vec()}}).projection(doc!{"userId":1,"name":1,"initials":1,"gender":1,"status":1,"profileStatus":1,"affinity":1,"workspaceGroupId":1,"impressions.host":1}).await?;
    let mut profiles = HashMap::new();
    while let Some(u) = users.try_next().await? {
        profiles.insert(text(&u, "userId").to_string(), u);
    }
    Ok(profiles)
}

pub(crate) async fn sync_requests_from_members(
    db: &Database,
    current: &Document,
    members: &[Document],
) -> Result<()> {
    let owner = text(current, "ownerUserId");
    let mut ids = vec![owner];
    let mut by_user = HashMap::new();
    for member in members {
        let uid = text(member, "userId");
        if !uid.is_empty() && uid != owner && by_user.insert(uid, member).is_none() {
            ids.push(uid)
        }
    }
    let profiles = request_profiles(db, &ids).await?;
    let now = iso(OffsetDateTime::now_utc());
    let mut updated = HashSet::new();
    let mut requests = Vec::new();
    for prior in asset_requests(current) {
        let uid = text(prior, "userId");
        let next = if !deleted_request(prior)
            && text(prior, "requestKind") != "manual"
            && let Some(member) = by_user.get(uid)
        {
            updated.insert(uid);
            if removed_asset_member(member) {
                let mut row = prior.clone();
                row.insert("status", "D");
                row
            } else {
                member_request(member, Some(prior), profiles.get(uid), &now)
            }
        } else {
            prior.clone()
        };
        requests.push(next);
    }
    for uid in ids.into_iter().skip(1) {
        if !updated.contains(uid) && !removed_asset_member(by_user[uid]) {
            requests.push(member_request(by_user[uid], None, profiles.get(uid), &now));
        }
    }
    let patch =
        member_requests_patch(db, current, requests, profiles.get(owner), &now, owner).await?;
    save_asset_requests(db, current, patch).await
}

pub(super) async fn member_requests_patch(
    db: &Database,
    current: &Document,
    requests: Vec<Document>,
    owner_profile: Option<&Document>,
    now: &str,
    actor: &str,
) -> Result<Document> {
    let mut patch =
        doc! {"requests":deduplicate_requests(requests),"updatedDate":now,"updatedUser":actor};
    let mut next = current.clone();
    next.extend(patch.clone());
    let (affinity, boost) =
        crate::domain::affinity::service::absolute_affinity::asset_scores(db, &next, owner_profile)
            .await?;
    patch.insert("affinity", affinity);
    patch.insert("boost", boost);
    Ok(patch)
}
