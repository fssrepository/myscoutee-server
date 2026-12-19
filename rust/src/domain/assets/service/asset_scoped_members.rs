use super::{
    asset_requests::{
        asset_requests, booking_scope, deleted_request, member_request, member_requests_patch,
        removed_asset_member, request_id, request_profiles, save_asset_requests,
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
    let mut window = None;
    for r in asset_requests(current)
        .filter(|r| booking_scope(r) == (event, stage) && !deleted_request(r))
    {
        if window.is_none() {
            window = r.get_document("booking").ok()
        }
        *active.entry(text(r, "userId")).or_default() += 1;
    }
    // A new member shares the booking window, never another person's payment or consent.
    let mut booking = doc! {"eventId":event,"subEventId":stage,"slotKey":stage,"quantity":1,"acceptedPolicyIds":[]};
    if let Some(window) = window {
        for key in [
            "eventTitle",
            "subEventTitle",
            "slotKey",
            "slotLabel",
            "timeframe",
            "startAtIso",
            "endAtIso",
        ] {
            if let Some(value) = window.get(key) {
                booking.insert(key, value.clone());
            }
        }
    }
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
            && !deleted_request(prev)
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
            && !removed_asset_member(&members[i])
        {
            scoped_request(&members[i], Some(prev), profiles.get(uid), &booking, now)
        } else {
            let mut removed = prev.clone();
            removed.insert("status", "D");
            removed
        };
        result.push(next)
    }
    for (i, m) in members.iter().enumerate() {
        let uid = text(m, "userId");
        if !uid.is_empty() && uid != owner && !retained.contains(&i) && !removed_asset_member(m) {
            result.push(scoped_request(m, None, profiles.get(uid), &booking, now))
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
    let owner_profile = profiles.get(owner);
    save_scoped_asset_requests(db, current, requests, owner_profile, &now, actor).await
}

// Change a single verified booking without replacing the other requests in its stage.
pub(crate) async fn apply_scoped_member(
    db: &Database,
    current: Document,
    event: &str,
    stage: &str,
    actor: &str,
    next: &Document,
) -> Result<Option<ScopedAssetChange>, StatusCode> {
    let owner = text(&current, "ownerUserId");
    let target = text(next, "userId");
    let id = text(&current, "assetId");
    let key = text(next, "syncKey");
    let mut requests = asset_requests(&current).cloned().collect::<Vec<_>>();
    let row = requests
        .iter_mut()
        .find(|r| {
            if text(r, "userId") != target
                || deleted_request(r)
                || !crate::domain::events::service::activities_resources::scoped_asset_request(
                    r, event, stage,
                )
            {
                return false;
            }
            let request = request_id(r);
            request == key
                || request.is_empty() && key == format!("asset-scope-request:{id}:{target}")
        })
        .ok_or(StatusCode::CONFLICT)?;
    if text(row, "requestKind") == "manual" || owner == target {
        return Ok(None);
    }
    let profiles = request_profiles(db, &[owner, target])
        .await
        .map_err(|_| STORAGE)?;
    let now = text(next, "updatedDate");
    if removed_asset_member(next) {
        row.insert("status", "D");
    } else {
        *row = scoped_request(next, Some(row), profiles.get(target), &Document::new(), now);
    }
    let owner_profile = profiles.get(owner);
    save_scoped_asset_requests(db, current, requests, owner_profile, now, actor)
        .await
        .map(Some)
}

async fn save_scoped_asset_requests(
    db: &Database,
    current: Document,
    requests: Vec<Document>,
    owner_profile: Option<&Document>,
    now: &str,
    actor: &str,
) -> Result<ScopedAssetChange, StatusCode> {
    let patch = member_requests_patch(db, &current, requests, owner_profile, now, actor)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scoped_booking_window() {
        let paid = doc! {"eventId":"e","subEventId":"s","startAtIso":"start","quantity":2,"paymentSessionId":"p","acceptedPolicyIds":["policy"],"totalAmount":80,"inventoryApplied":true};
        let asset = doc! {"ownerUserId":"owner","requests":[{"_id":"a","userId":"a","status":"accepted","booking":paid}]};
        let members = [
            doc! {"id":"a","userId":"a","status":"removed"},
            doc! {"userId":"b","status":"pending"},
        ];
        let rows =
            replace_scoped_requests(&asset, "e", "s", &members, &HashMap::new(), "now").unwrap();
        assert_eq!(rows.len(), 2);
        assert!(deleted_request(&rows[0]));
        assert_eq!(
            text(rows[0].get_document("booking").unwrap(), "paymentSessionId"),
            "p"
        );
        let next = rows[1].get_document("booking").unwrap();
        assert_eq!(text(next, "startAtIso"), "start");
        assert_eq!(next.get_i32("quantity").unwrap(), 1);
        assert!(next.get_array("acceptedPolicyIds").unwrap().is_empty());
        for key in ["paymentSessionId", "totalAmount", "inventoryApplied"] {
            assert!(!next.contains_key(key));
        }
    }
}
