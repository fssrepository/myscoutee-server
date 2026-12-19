use super::{
    asset_requests::{
        asset_requests, booking_scope, deleted_request, member_request, member_requests_patch,
        request_id, request_profiles, save_asset_requests,
    },
    asset_tickets::text,
};
use crate::domain::events::service::scoped_asset_members::manager;
use axum::http::StatusCode;
use mongodb::{
    Database,
    bson::{Document, doc},
};
use myscoutee_base::common::{first_non_blank, iso};
use std::collections::{HashMap, HashSet};
use time::OffsetDateTime;
const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;

pub struct ScopedAssetChange {
    pub before: Document,
    pub after: Document,
}

async fn managed_asset(
    db: &Database,
    id: &str,
    event: &str,
    stage: &str,
    actor: &str,
) -> Result<Document, StatusCode> {
    if [id, event, stage, actor].contains(&"") {
        return Err(StatusCode::FORBIDDEN);
    }
    let asset = db
        .collection::<Document>("assets")
        .find_one(doc! {"assetId":id,"status":{"$ne":"T"}})
        .await
        .map_err(|_| STORAGE)?
        .ok_or(StatusCode::FORBIDDEN)?;
    if text(&asset,"ownerUserId")==actor||db.collection::<Document>("activityMembers").find_one(doc!{"ownerType":"asset","ownerId":id,"userId":actor,"status":"accepted","role":{"$in":["Manager","Admin"]}}).projection(doc!{"_id":1}).await.map_err(|_|STORAGE)?.is_some()||manager(db,id,event,stage).await.map_err(|_|STORAGE)?==actor{
 Ok(asset)
 }else{Err(StatusCode::FORBIDDEN)}
}

fn scoped_request(
    member: &Document,
    previous: Option<&Document>,
    profile: Option<&Document>,
    booking: &Document,
    now: &str,
) -> Document {
    let mut req = member_request(member, previous, profile, now);
    if profile.is_none() {
        for k in ["name", "initials", "gender"] {
            req.insert(k, text(member, k));
        }
    }
    let note = text(member, "statusText");
    if !note.is_empty() {
        req.insert("note", note);
    }
    if text(&req, "requestedAtIso").is_empty() {
        req.insert(
            "requestedAtIso",
            first_non_blank([text(member, "actionAtIso"), now]),
        );
    }
    if !req.contains_key("booking") {
        req.insert("booking", booking);
    }
    req
}

fn replace_scoped_requests(
    current: &Document,
    event: &str,
    stage: &str,
    members: &[Document],
    profiles: &HashMap<String, Document>,
    now: &str,
) -> Result<Vec<Document>, StatusCode> {
    let owner = text(current, "ownerUserId");
    let mut by_key = HashMap::new();
    let mut by_user = HashMap::<_, Vec<usize>>::new();
    for (i, m) in members.iter().enumerate() {
        let uid = text(m, "userId");
        let key = text(m, "id");
        if uid.is_empty() || uid == owner {
            continue;
        }
        if !key.is_empty() && by_key.insert(key, i).is_some() {
            return Err(StatusCode::CONFLICT);
        }
        by_user.entry(uid).or_default().push(i);
    }
    let mut active = HashMap::<_, usize>::new();
    let mut booking = None;
    for r in asset_requests(current).filter(|r| booking_scope(r) == (event, stage)) {
        if booking.is_none() {
            booking = r.get_document("booking").ok()
        }
        if !deleted_request(r) {
            *active.entry(text(r, "userId")).or_default() += 1;
        }
    }
    let minimal = doc! {"eventId":event,"subEventId":stage,"slotKey":stage,"quantity":1,"acceptedPolicyIds":[]};
    let booking = booking.unwrap_or(&minimal);
    let mut retained = HashSet::new();
    let mut result = Vec::new();
    for prev in asset_requests(current) {
        if booking_scope(prev) != (event, stage) {
            result.push(prev.clone());
            continue;
        }
        let uid = text(prev, "userId");
        let mut idx = by_key.get(request_id(prev).as_str()).copied();
        if idx.is_some_and(|i| text(&members[i], "userId") != uid) {
            return Err(StatusCode::CONFLICT);
        }
        if idx.is_none()
            && active.get(uid) == Some(&1)
            && let Some([i]) = by_user.get(uid).map(Vec::as_slice)
        {
            idx = Some(*i)
        }
        if let Some(i) = idx {
            retained.insert(i);
        }
        // Keep manual rows and the successor's own booking after a take-over.
        let next = if deleted_request(prev) || text(prev, "requestKind") == "manual" || uid == owner
        {
            prev.clone()
        } else if let Some(i) = idx
            && text(&members[i], "status") != "deleted"
        {
            scoped_request(&members[i], Some(prev), profiles.get(uid), booking, now)
        } else {
            let mut removed = prev.clone();
            removed.insert("status", "D");
            removed
        };
        result.push(next)
    }
    for (i, m) in members.iter().enumerate() {
        let uid = text(m, "userId");
        if !uid.is_empty()
            && uid != owner
            && !retained.contains(&i)
            && text(m, "status") != "deleted"
        {
            result.push(scoped_request(m, None, profiles.get(uid), booking, now))
        }
    }
    Ok(result)
}

pub async fn replace_scoped_asset_members(
    db: &Database,
    id: &str,
    event: &str,
    stage: &str,
    actor: &str,
    members: &[Document],
) -> Result<ScopedAssetChange, StatusCode> {
    let current = managed_asset(db, id, event, stage, actor).await?;
    let owner = text(&current, "ownerUserId");
    let mut ids = HashSet::from([owner]);
    ids.extend(
        members
            .iter()
            .map(|m| text(m, "userId"))
            .filter(|id| !id.is_empty()),
    );
    let profiles = request_profiles(db, &ids.into_iter().collect::<Vec<_>>())
        .await
        .map_err(|_| STORAGE)?;
    let now = iso(OffsetDateTime::now_utc());
    let requests = replace_scoped_requests(&current, event, stage, members, &profiles, &now)?;
    let patch = member_requests_patch(db, &current, requests, profiles.get(owner), &now, actor)
        .await
        .map_err(|_| STORAGE)?;
    save_asset_requests(db, &current, patch.clone())
        .await
        .map_err(|_| STORAGE)?;
    let mut after = current.clone();
    after.extend(patch);
    Ok(ScopedAssetChange {
        before: current,
        after,
    })
}
