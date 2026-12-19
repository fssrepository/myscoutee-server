use super::home_user_profile::text;
use crate::domain::accounts::api::following_events::boundary;
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
};
use myscoutee_base::{
    common::{distinct_ids, iso},
    domain::accounts::{
        FriendshipReads, count, profile_strings, service::friendship_facts::FriendshipFacts,
    },
};
use serde_json::{Value, json};
use std::collections::HashSet;
use time::OffsetDateTime;
const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;

pub async fn change(
    db: &Database,
    uid: &str,
    organizer: &str,
    follow: bool,
) -> Result<Value, StatusCode> {
    if organizer.trim().is_empty() || organizer == uid {
        return Err(StatusCode::BAD_REQUEST);
    }
    if follow {
        db.collection::<Document>("users").find_one(doc!{"userId":organizer,"profileStatus":{"$nin":["deleted","blocked","inactive","onboarding"]}}).projection(doc!{"_id":1}).await.map_err(|_|STORAGE)?.ok_or(StatusCode::NOT_FOUND)?;
    }
    update(db, uid, organizer, follow).await
}

async fn calculate(
    db: &Database,
    viewer: &str,
    ids: &[String],
    now: OffsetDateTime,
) -> Result<(i32, Option<String>), StatusCode> {
    if ids.is_empty() {
        return Ok((0, None));
    }
    let friends = FriendshipFacts(db)
        .load_friend_ids(viewer)
        .await
        .map_err(|_| STORAGE)?;
    let mut rows=db.collection::<Document>("events").find(doc!{"creatorUserId":{"$in":ids},"status":"A","generated":{"$ne":true}})
 .projection(doc!{"creatorUserId":1,"sourceId":1,"status":1,"eventType":1,"parentEventId":1,"visibility":1,"startAtIso":1,"endAtIso":1}).await.map_err(|_|STORAGE)?;
    let mut sources = HashSet::new();
    let mut expiry = None;
    while let Some(row) = rows.try_next().await.map_err(|_| STORAGE)? {
        if let Some(end) = boundary(&row, viewer, &friends, now) {
            sources.insert(text(&row, "sourceId").to_owned());
            if expiry.is_none_or(|old| end < old) {
                expiry = Some(end)
            }
        }
    }
    Ok((sources.len() as i32, expiry.map(iso)))
}

async fn update(
    db: &Database,
    uid: &str,
    organizer: &str,
    follow: bool,
) -> Result<Value, StatusCode> {
    let users = db.collection::<Document>("users");
    for _ in 0..5 {
        let row = users
            .find_one(doc! {"userId":uid})
            .projection(doc! {"following":1})
            .await
            .map_err(|_| STORAGE)?
            .ok_or(StatusCode::NOT_FOUND)?;
        let empty = Document::new();
        let prior = row.get_document("following").unwrap_or(&empty);
        let mut ids = distinct_ids(
            profile_strings(prior, "organizerIds")
                .iter()
                .map(String::as_str),
        );
        if !organizer.is_empty() {
            if follow && !ids.iter().any(|k| k == organizer) {
                ids.push(organizer.to_owned());
            }
            if !follow {
                ids.retain(|k| k != organizer);
            }
        }
        let (total, expiry) = calculate(db, uid, &ids, OffsetDateTime::now_utc()).await?;
        let next = doc! {"organizerIds":&ids,"eventCount":total,"nextExpiryAtIso":&expiry};
        let saved = users
            .update_one(
                doc! {"userId":uid,"following":row.get("following")},
                doc! {"$set":{"following":next}},
            )
            .await
            .map_err(|_| STORAGE)?;
        if saved.matched_count > 0 {
            return Ok(
                json!({"organizerIds":ids,"eventCount":total,"nextExpiryAtIso":expiry,"eventCountDelta":i64::from(total)-count(prior,"eventCount")}),
            );
        }
    }
    Err(StatusCode::CONFLICT)
}

pub async fn refresh_for_organizers(
    db: &Database,
    ids: &HashSet<String>,
) -> Result<(), StatusCode> {
    if ids.is_empty() {
        return Ok(());
    }
    let mut rows = db
        .collection::<Document>("users")
        .find(doc! {"following.organizerIds":{"$in":ids.iter().collect::<Vec<_>>()}})
        .projection(doc! {"userId":1})
        .await
        .map_err(|_| STORAGE)?;
    while let Some(u) = rows.try_next().await.map_err(|_| STORAGE)? {
        update(db, text(&u, "userId"), "", false).await?;
    }
    Ok(())
}

pub async fn members(db: &Database, user: &Document) -> Result<Value, StatusCode> {
    let ids = user
        .get_document("following")
        .map(|d| profile_strings(d, "organizerIds"))
        .unwrap_or_default();
    if ids.is_empty() {
        return Ok(json!([]));
    }
    let mut rows: Vec<Document> = db
        .collection::<Document>("users")
        .find(doc! {"userId":{"$in":ids}})
        .projection(doc! {"userId":1,"name":1,"initials":1,"gender":1,"city":1,"images":1})
        .await
        .map_err(|_| STORAGE)?
        .try_collect()
        .await
        .map_err(|_| STORAGE)?;
    rows.sort_by_cached_key(|row| {
        (
            row.get_str("name").is_err(),
            text(row, "name").to_lowercase(),
        )
    });
    Ok(Value::Array(rows.into_iter().map(|u|json!({
 "id":u.get("userId"),"userId":u.get("userId"),"name":u.get("name"),"initials":u.get("initials"),"gender":u.get("gender"),"city":u.get("city"),
 "avatarUrl":u.get_array("images").ok().and_then(|a|a.first()).and_then(Bson::as_str),"role":"Member","status":"accepted"
 })).collect()))
}

pub async fn refresh_for_viewers(db: &Database, ids: &[String]) -> Result<(), StatusCode> {
    for id in distinct_ids(ids.iter().map(String::as_str)) {
        update(db, &id, "", false).await?;
    }
    Ok(())
}
