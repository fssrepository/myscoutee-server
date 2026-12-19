use super::{
    activities_members::text, event_ownership::stored_status,
    event_slot_read_model::slot_parent_full,
};
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    Database, IndexModel,
    bson::{Bson, Document, doc, oid::ObjectId},
    options::IndexOptions,
};
use myscoutee_base::{
    common::{bootstrap::Error, iso},
    domain::accounts::{
        FriendshipReads, count, profile_strings, service::friendship_facts::FriendshipFacts,
    },
};
use std::collections::HashMap;
use time::OffsetDateTime;
use uuid::Uuid;

pub(super) const SUBSCRIPTIONS: &str = "eventWatchSubscriptions";

pub async fn ensure_indexes(db: &Database) -> mongodb::error::Result<()> {
    let index = |keys: Document, name: &str, unique: bool, sparse: bool| {
        IndexModel::builder()
            .keys(keys)
            .options(
                IndexOptions::builder()
                    .name(name.to_owned())
                    .unique(unique.then_some(true))
                    .sparse(sparse.then_some(true))
                    .build(),
            )
            .build()
    };
    db.collection::<Document>(SUBSCRIPTIONS)
        .create_indexes([
            index(
                doc! {"userId":1,"eventId":1},
                "event_watch_user_event",
                true,
                false,
            ),
            index(
                doc! {"userId":1,"updatedDate":-1},
                "event_watch_user_updated",
                false,
                false,
            ),
            index(
                doc! {"eventId":1,"updatedDate":-1},
                "event_watch_event_updated",
                false,
                false,
            ),
            index(doc! {"syncKey":1}, "event_watch_sync_key", true, true),
        ])
        .await?;
    Ok(())
}

// Watching prioritizes the creator's copy even when a participant's copy is still active.
pub(super) async fn watch_events(
    db: &Database,
    ids: &[String],
) -> mongodb::error::Result<HashMap<String, Document>> {
    let mut best = HashMap::new();
    if ids.is_empty() {
        return Ok(best);
    }
    let mut rows=db.collection::<Document>("events").find(doc!{"sourceId":{"$in":ids.to_vec()}}).projection(doc!{
 "sourceId":1,"workspaceGroupId":1,"ownerUserId":1,"creatorUserId":1,"parentEventId":1,"generated":1,"status":1,"visibility":1,
 "acceptedMemberUserIds":1,"acceptedMembers":1,"capacityTotal":1,"full":1,"slotsEnabled":1,"upcomingSlots.capacityTotal":1,
 "upcomingSlots.acceptedMembers":1,"title":1,"imageUrl":1,
 }).await?;
    let score = |event: &Document| {
        (
            text(event, "ownerUserId") == text(event, "creatorUserId"),
            stored_status(event) == "A",
        )
    };
    while let Some(event) = rows.try_next().await? {
        let id = text(&event, "sourceId");
        if id.is_empty()
            || event.get_bool("generated") == Ok(true)
            || !text(&event, "parentEventId").is_empty()
        {
            continue;
        }
        if best.get(id).is_none_or(|old| score(old) < score(&event)) {
            best.insert(id.to_owned(), event);
        }
    }
    Ok(best)
}

pub(super) fn watch_member(event: &Document, uid: &str) -> bool {
    !uid.is_empty()
        && (text(event, "creatorUserId") == uid
            || text(event, "ownerUserId") == uid
            || profile_strings(event, "acceptedMemberUserIds")
                .iter()
                .any(|id| id == uid))
}

pub(super) async fn watch_visible(
    db: &Database,
    event: &Document,
    uid: &str,
) -> Result<bool, Error> {
    if uid.is_empty() || stored_status(event) != "A" {
        return Ok(false);
    }
    match text(event, "visibility") {
        "Invitation only" => Ok(false),
        "Friends only" => {
            FriendshipFacts(db)
                .pair_exists(text(event, "creatorUserId"), uid)
                .await
        }
        _ => Ok(true),
    }
}

pub(super) fn watch_availability(event: &Document) -> (bool, i32) {
    let available = |row: &Document| {
        (count(row, "capacityTotal") - count(row, "acceptedMembers")).max(0) as i32
    };
    if event.get_bool("slotsEnabled") == Ok(true) && event.get_bool("generated") != Ok(true) {
        let slots = event
            .get_array("upcomingSlots")
            .map(Vec::as_slice)
            .unwrap_or_default();
        let places = slots
            .iter()
            .filter_map(Bson::as_document)
            .map(available)
            .sum();
        return (slot_parent_full(slots), places);
    }
    if event.get_bool("full") == Ok(true) {
        return (true, 0);
    }
    let places = available(event);
    (count(event, "capacityTotal") > 0 && places == 0, places)
}

pub struct WatchResult {
    pub watched: bool,
    pub changed: bool,
}

pub async fn watch_event(
    db: &Database,
    user: &Document,
    id: &str,
    watch: bool,
) -> Result<WatchResult, StatusCode> {
    let uid = text(user, "userId");
    let id = id.trim();
    if uid.is_empty() {
        return Err(StatusCode::UNAUTHORIZED);
    }
    if id.is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let filter = doc! {"userId":uid,"eventId":id};
    let c = db.collection::<Document>(SUBSCRIPTIONS);
    if watch {
        let events = watch_events(db, &[id.to_owned()])
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        let event = events
            .get(id)
            .filter(|e| {
                stored_status(e) == "A"
                    && text(e, "workspaceGroupId") == text(user, "workspaceGroupId")
            })
            .ok_or(StatusCode::NOT_FOUND)?;
        if !watch_member(event, uid) {
            if !watch_visible(db, event, uid)
                .await
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
            {
                return Err(StatusCode::NOT_FOUND);
            }
            let (full, capacity) = watch_availability(event);
            let now = iso(OffsetDateTime::now_utc());
            let result=c.update_one(filter,doc!{"$setOnInsert":{
 "_id":ObjectId::new(),"syncKey":Uuid::new_v4().to_string(),"createdDate":&now,"createdUser":uid,"updatedDate":now,"updatedUser":uid,
 "lastObservedFull":full,"lastObservedAvailableCapacity":capacity,
 }}).upsert(true).await.map_err(|_|StatusCode::SERVICE_UNAVAILABLE)?;
            return Ok(WatchResult {
                watched: true,
                changed: result.upserted_id.is_some(),
            });
        }
    }
    let result = c
        .delete_one(filter)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(WatchResult {
        watched: false,
        changed: result.deleted_count > 0,
    })
}

// Participants receive their own lifecycle notification, even if they also watch the event.
pub async fn watchlist_audience(
    db: &Database,
    event: &Document,
    snapshot: &Document,
    actor: &str,
) -> Result<Vec<String>, StatusCode> {
    let id = text(event, "sourceId");
    if id.is_empty()
        || super::event_slot_read_model::generated_slot(event)
        || text(event, "eventType").eq_ignore_ascii_case("tournament-room")
        || stored_status(event) != "A"
    {
        return Ok(vec![]);
    }
    let mut tracked = std::collections::HashSet::from([actor.to_owned()]);
    for key in [
        "acceptedMemberUserIds",
        "pendingMemberUserIds",
        "invitedMemberUserIds",
        "pendingRequestMemberUserIds",
    ] {
        tracked.extend(profile_strings(snapshot, key));
    }
    let mut rows = db
        .collection::<Document>(SUBSCRIPTIONS)
        .find(doc! {"eventId":id})
        .projection(doc! {"userId":1})
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let mut audience = Vec::new();
    while let Some(row) = rows
        .try_next()
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
    {
        let uid = text(&row, "userId");
        if !uid.is_empty()
            && tracked.insert(uid.to_owned())
            && watch_visible(db, event, uid)
                .await
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        {
            audience.push(uid.to_owned())
        }
    }
    Ok(audience)
}
