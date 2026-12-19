use super::{
    activities_members::{
        invitation, load_event_managers, refresh_event_members, resource, role_of, status, text,
    },
    event_vip_invitation::issue,
};
use crate::domain::access::security::member_policy_facts::event_member_allowed;
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc, oid::ObjectId},
    error::{ErrorKind, WriteFailure},
};
use myscoutee_base::{
    common::{distinct_ids, first_non_blank, iso},
    domain::accounts::{count, profile_strings},
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
};
use time::OffsetDateTime;
use tokio::sync::Mutex;
use uuid::Uuid;

const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;

// Bound the lock table while serializing admission checks for the same event.
static EVENT_JOIN_LOCKS: [Mutex<()>; 256] = [const { Mutex::const_new(()) }; 256];
pub(crate) fn event_join_lock(id: &str) -> &'static Mutex<()> {
    let mut hash = DefaultHasher::new();
    id.hash(&mut hash);
    &EVENT_JOIN_LOCKS[hash.finish() as usize % EVENT_JOIN_LOCKS.len()]
}

#[derive(Default)]
pub struct InviteResult {
    pub event: Document,
    pub invited: Vec<String>,
    pub rejections: Vec<Value>,
}
pub(super) fn occupies_capacity(m: &Document) -> bool {
    m.get_bool("organizerOnly") != Ok(true)
        && (matches!(status(m), "accepted" | "I") || status(m) == "pending" && invitation(m))
}

pub async fn invite_event_members(
    db: &Database,
    user: &Document,
    id: &str,
    ids: &[String],
) -> Result<InviteResult, StatusCode> {
    if id.is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }
    if !event_member_allowed(db, "event.member.invite", id, user)
        .await
        .map_err(|_| STORAGE)?
    {
        return Err(StatusCode::FORBIDDEN);
    }
    persist_event_invites(db, text(user, "userId"), id, ids, None).await
}

pub async fn claim_event_member(
    db: &Database,
    invite: &Document,
    event: &Document,
    uid: &str,
) -> Result<bool, StatusCode> {
    let owner = text(invite, "ownerUserId");
    let id = text(invite, "eventId");
    if text(invite, "claimedUserId") != uid
        || text(event, "sourceId") != id
        || invite.get_bool("reusable") != Ok(true) && text(event, "ownerUserId") != owner
    {
        return Err(StatusCode::FORBIDDEN);
    }
    let result = persist_event_invites(db, owner, id, &[uid.to_owned()], Some(event)).await?;
    if result
        .rejections
        .iter()
        .any(|r| r["reason"] != "already-member")
    {
        return Err(StatusCode::CONFLICT);
    }
    Ok(!result.invited.is_empty())
}

pub(super) async fn persist_event_invites(
    db: &Database,
    actor: &str,
    id: &str,
    ids: &[String],
    record: Option<&Document>,
) -> Result<InviteResult, StatusCode> {
    let _guard = event_join_lock(id).lock().await;

    let mut result = InviteResult::default();
    let events = db.collection::<Document>("events");
    if let Some(row) = record {
        result.event = row.clone();
    } else {
        let selected = resource(db, "event", id).await.map_err(|_| STORAGE)?;
        if !selected.is_empty() {
            result.event=events.find_one(doc!{"_id":selected.get("_id")}).projection(doc!{"sourceId":1,"title":1,"imageUrl":1,"location":1,"updatedDate":1,"createdDate":1,"startAtIso":1,"pricing":1,"creatorUserId":1,"admins":1,"capacityTotal":1}).await.map_err(|_|STORAGE)?.ok_or(STORAGE)?;
        }
    }
    let event = &result.event;
    let members = db.collection::<Document>("activityMembers");
    let mut rows = members
        .find(doc! {"ownerType":"event","ownerId":id})
        .await
        .map_err(|_| STORAGE)?;
    let mut organizer = text(event, "creatorUserId") == actor
        || profile_strings(event, "admins").iter().any(|u| u == actor);
    let mut by_user = HashMap::new();
    let mut occupied = HashSet::new();
    while let Some(m) = rows.try_next().await.map_err(|_| STORAGE)? {
        let uid = text(&m, "userId");
        if uid.is_empty() {
            continue;
        }
        if occupies_capacity(&m) {
            occupied.insert(uid.to_owned());
        }
        if uid == actor
            && status(&m) == "accepted"
            && matches!(text(&m, "role"), "Admin" | "Manager")
        {
            organizer = true
        }
        by_user.insert(uid.to_owned(), m);
    }
    let total = count(event, "capacityTotal") as usize;
    let now = iso(OffsetDateTime::now_utc());
    let empty = Document::new();
    let mut managers = None;
    let mut inserted = vec![];
    let mut updated = vec![];
    for uid in distinct_ids(ids.iter().map(String::as_str)) {
        let previous = by_user.get(&uid);
        let current = previous.unwrap_or(&empty);
        if previous.is_some() && status(current) != "deleted" {
            result
                .rejections
                .push(json!({"userId":uid,"reason":"already-member"}));
            continue;
        }
        if total > 0 && occupied.len() >= total && !occupied.contains(&uid) {
            result
                .rejections
                .push(json!({"userId":uid,"reason":"capacity-full"}));
            continue;
        }
        if managers.is_none() {
            managers = Some(load_event_managers(db, id).await.map_err(|_| STORAGE)?);
        }
        let mut next = doc! {"ownerType":"event","ownerId":id,"userId":&uid,"status":"pending","pendingSource":"admin","requestKind":"invite","invitedByUserId":actor,"actionAtIso":&now,"updatedDate":&now,"updatedUser":actor,"organizerOnly":current.get_bool("organizerOnly").unwrap_or_default(),"votingEligible":false};
        let role = match text(current, "role") {
            r @ ("Manager" | "Admin") => r,
            _ => role_of(&next, event, managers.as_ref().unwrap()),
        };
        next.insert("role", role.to_owned());
        let sync_key = text(current, "syncKey");
        next.insert(
            "syncKey",
            if sync_key.is_empty() {
                Uuid::new_v4().to_string()
            } else {
                sync_key.to_owned()
            },
        );
        for k in ["metAtIso", "createdDate"] {
            next.insert(k, first_non_blank([text(current, k), &now]).unwrap());
        }
        next.insert(
            "metWhere",
            first_non_blank([text(current, "metWhere"), text(event, "location")])
                .unwrap_or_default(),
        );
        next.insert(
            "createdUser",
            if previous.is_some() {
                text(current, "createdUser")
            } else {
                actor
            },
        );
        issue(&mut next, current, organizer, event.get("pricing"), &now);
        if occupies_capacity(&next) {
            occupied.insert(uid.clone());
        }
        if previous.is_some() {
            updated.push((
                doc! {"_id":current.get("_id"),"status":current.get("status")},
                next,
            ));
        } else {
            next.insert("_id", ObjectId::new());
            inserted.push(next);
        }
        result.invited.push(uid);
    }
    if result.invited.is_empty() {
        return Ok(result);
    }
    if !inserted.is_empty() {
        members
            .insert_many(inserted)
            .await
            .map_err(|e| match e.kind.as_ref() {
                ErrorKind::Write(WriteFailure::WriteError(e)) if e.code == 11000 => {
                    StatusCode::CONFLICT
                }
                ErrorKind::InsertMany(e)
                    if e.write_errors
                        .as_ref()
                        .is_some_and(|errors| errors.iter().any(|e| e.code == 11000)) =>
                {
                    StatusCode::CONFLICT
                }
                _ => STORAGE,
            })?;
    }
    for (filter, next) in updated {
        let write = members
            .update_one(filter, doc! {"$set":next})
            .await
            .map_err(|_| STORAGE)?;
        if write.matched_count == 0 {
            return Err(StatusCode::CONFLICT);
        }
    }
    if !event.is_empty() {
        refresh_event_members(db, id, false)
            .await
            .map_err(|_| STORAGE)?;
    }
    Ok(result)
}
