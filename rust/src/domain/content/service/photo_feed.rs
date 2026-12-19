use super::super::{
    dto::photo_feed_dtos::{FeedCreate, FeedCursor, FeedSync},
    mapper::photo_feed::feed_post,
    repository::photo_feed::{self as posts, POSTS},
};
use super::content_moderation::{duplicate, register_content, remove_feed};
use crate::domain::events::service::activity_event_lists::feed_event_options;
use axum::http::StatusCode;
use mongodb::{
    Database,
    bson::{self, Bson, Document, doc},
};
use myscoutee_base::{
    common::{iso, parse_exact_instant},
    domain::{
        accounts::count,
        media::{
            api::{extract_key, public_key, valid_key},
            dto::normalize_image_details,
        },
    },
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use time::OffsetDateTime;
use uuid::Uuid;
const BAD: StatusCode = StatusCode::BAD_REQUEST;
const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;

fn coordinate(value: Option<&Bson>) -> Result<f64, StatusCode> {
    match value {
        Some(Bson::Double(n)) => Ok(*n),
        Some(Bson::Int32(n)) => Ok(f64::from(*n)),
        Some(Bson::Int64(n)) => Ok(*n as f64),
        _ => Err(BAD),
    }
}
fn point(user: &Document) -> Result<(f64, f64), StatusCode> {
    let p = user.get_document("locationCoordinates").map_err(|_| BAD)?;
    let lat = coordinate(p.get("latitude"))?;
    let lon = coordinate(p.get("longitude"))?;
    if lat.abs() <= 90.0 && lon.abs() <= 180.0 {
        Ok((lat, lon))
    } else {
        Err(BAD)
    }
}
fn valid_id(id: &str) -> bool {
    id.len() == 36 && Uuid::try_parse(id).is_ok()
}
fn valid_image(url: &str, owner: &str) -> bool {
    let Some((path, query)) = url.split_once('?') else {
        return false;
    };
    if !matches!(
        path,
        "/api/media/private" | "/api/media/public" | "/media/private" | "/media/public"
    ) || !query.starts_with("key=")
        || query.contains(['&', '#'])
    {
        return false;
    }
    let Some(key) = extract_key(url) else {
        return false;
    };
    if key.starts_with(&format!("images/{owner}/"))
        || key.starts_with(&format!("private/images/{owner}/"))
    {
        valid_key(&key)
    } else {
        public_key(&key)
    }
}

async fn new_post(
    db: &Database,
    user: &Document,
    req: FeedCreate,
    (lat, lon): (f64, f64),
) -> Result<Document, StatusCode> {
    let owner = user
        .get_str("userId")
        .map_err(|_| StatusCode::UNAUTHORIZED)?;
    let urls = req.image_urls;
    if !(1..=5).contains(&urls.len()) {
        return Err(BAD);
    }
    let mut seen = HashSet::new();
    if urls
        .iter()
        .any(|url| !seen.insert(url) || !valid_image(url, owner))
    {
        return Err(BAD);
    }
    let mut details =
        normalize_image_details(&req.image_details.unwrap_or_default(), &urls).map_err(|_| BAD)?;
    let ids = urls
        .iter()
        .map(|u| {
            details
                .get(u)
                .and_then(|d| d.event.as_ref())
                .map(|e| e.id.clone())
                .filter(|s| !s.is_empty())
                .ok_or(BAD)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let options = feed_event_options(db, user, Some(&ids))
        .await
        .map_err(|_| STORAGE)?;
    let refs: HashMap<_, _> = options
        .iter()
        .map(|o| (o.event.id.as_str(), &o.event))
        .collect();
    for detail in details.values_mut() {
        let id = &detail.event.as_ref().ok_or(BAD)?.id;
        let linked = *refs.get(id.as_str()).ok_or(BAD)?;
        detail.location = linked.location.clone();
        detail.event = Some(linked.clone());
    }
    let avatar = user
        .get_array("images")
        .ok()
        .and_then(|a| a.first())
        .and_then(Bson::as_str)
        .unwrap_or_default();
    let details = bson::to_document(&details).map_err(|_| BAD)?;
    Ok(
        doc! {"_id":req.id,"creatorUserId":owner,"creatorName":user.get("name"),"creatorAvatarUrl":avatar,"createdAtIso":iso(OffsetDateTime::now_utc()),"imageUrls":urls,"imageDetails":details,"workspaceGroupId":user.get("workspaceGroupId"),"moderationStatus":"under-review","locationGeo":{"type":"Point","coordinates":[lon,lat]}},
    )
}

pub async fn create(db: &Database, user: &Document, req: FeedCreate) -> Result<Value, StatusCode> {
    if !valid_id(&req.id) {
        return Err(BAD);
    }
    let location = point(user)?;
    let owner = user
        .get_str("userId")
        .map_err(|_| StatusCode::UNAUTHORIZED)?;
    let posts = db.collection::<Document>(POSTS);
    let id = req.id.clone();
    let post = match posts
        .find_one(doc! {"_id":&id})
        .await
        .map_err(|_| STORAGE)?
    {
        Some(p) => p,
        None => {
            let post = new_post(db, user, req, location).await?;
            match posts.insert_one(&post).await {
                Ok(_) => post,
                Err(e) if duplicate(&e) => posts
                    .find_one(doc! {"_id":&id})
                    .await
                    .map_err(|_| STORAGE)?
                    .ok_or(StatusCode::CONFLICT)?,
                Err(_) => return Err(STORAGE),
            }
        }
    };
    if post.get_str("creatorUserId") != Ok(owner) {
        return Err(StatusCode::CONFLICT);
    }
    let first = post
        .get_array("imageUrls")
        .ok()
        .and_then(|a| a.first())
        .ok_or(STORAGE)?;
    let caption = post
        .get_document("imageDetails")
        .ok()
        .and_then(|details| details.get_document(first.as_str()?).ok())
        .and_then(|d| d.get("caption"));
    let empty = Bson::String(String::new());
    let scope = post
        .get_str("workspaceGroupId")
        .ok()
        .filter(|s| !s.is_empty());
    let published = register_content(
        db,
        "feed",
        &id,
        scope,
        post.get("creatorUserId"),
        caption.or(Some(&empty)),
        Some(first),
    )
    .await?;
    Ok(feed_post(
        &post,
        published.item.get("status"),
        published.counts.as_ref(),
    ))
}

pub async fn remove(db: &Database, user: &Document, id: &str) -> Result<Value, StatusCode> {
    let owner = user
        .get_str("userId")
        .map_err(|_| StatusCode::UNAUTHORIZED)?;
    let post = db
        .collection::<Document>(POSTS)
        .find_one(doc! {"_id":id})
        .projection(doc! {"creatorUserId":1,"workspaceGroupId":1})
        .await
        .map_err(|_| STORAGE)?
        .ok_or(StatusCode::NOT_FOUND)?;
    if post.get_str("creatorUserId") != Ok(owner) {
        return Err(StatusCode::FORBIDDEN);
    }
    let scope = post
        .get_str("workspaceGroupId")
        .ok()
        .filter(|s| !s.is_empty());
    Ok(json!(remove_feed(db, id, owner, scope).await?))
}

pub async fn seen(
    db: &Database,
    user: &Document,
    mut ids: Vec<String>,
    limit: usize,
) -> Result<Vec<String>, StatusCode> {
    if ids.is_empty() || ids.len() > limit || !ids.iter().all(|id| valid_id(id)) {
        return Err(BAD);
    }
    let mut known = HashSet::with_capacity(ids.len());
    ids.retain(|id| known.insert(id.clone()));
    posts::mark_seen(db, user, &ids)
        .await
        .map_err(|_| STORAGE)?;
    Ok(ids)
}
fn parse_cursor(value: Option<&str>) -> Result<Option<FeedCursor>, StatusCode> {
    let Some(raw) = value.filter(|s| !s.trim().is_empty()) else {
        return Ok(None);
    };
    let mut parts = raw.split('|');
    let bucket = parts.next().ok_or(BAD)?.parse::<i32>().map_err(|_| BAD)?;
    let created = parts.next().ok_or(BAD)?;
    let id = parts.next().ok_or(BAD)?;
    if !valid_id(id)
        || parts.next().is_some()
        || !(0..=5000).contains(&bucket)
        || parse_exact_instant(created).is_none()
    {
        return Err(BAD);
    }
    Ok(Some(FeedCursor {
        bucket,
        created_at_iso: created.into(),
        id: id.into(),
    }))
}

pub async fn page(
    db: &Database,
    user: &Document,
    q: FeedSync,
    sync: bool,
) -> Result<Value, StatusCode> {
    let status = q.status.as_str();
    if !matches!(
        status,
        "public" | "seen" | "accepted" | "under-review" | "rejected" | "blocked"
    ) || sync && status != "public"
    {
        return Err(BAD);
    }
    let location = point(user)?;
    let cursor = parse_cursor(q.cursor.as_deref())?;
    if sync {
        seen(db, user, q.seen_post_ids, 5000).await?;
    }
    let limit = q.page_size.clamp(1, 50);
    let mut rows = posts::page(db, user, status, location, cursor, limit + 1)
        .await
        .map_err(|_| STORAGE)?;
    let mut next = None;
    if rows.len() > limit as usize {
        rows.truncate(limit as usize);
        let last = rows.last().ok_or(STORAGE)?;
        next = Some(format!(
            "{}|{}|{}",
            count(last, "distanceBucket"),
            last.get_str("createdAtIso").map_err(|_| STORAGE)?,
            last.get_str("_id").map_err(|_| STORAGE)?
        ));
    }
    let items: Vec<_> = rows
        .iter()
        .map(|p| feed_post(p, p.get("moderationStatus"), None))
        .collect();
    let counters = user.get_document("feedCounters").ok();
    let counts = counters.and_then(|c| c.get_document("counts").ok());
    let total = if matches!(status, "public" | "seen") {
        posts::count_feed(db, user, status)
            .await
            .map_err(|_| STORAGE)?
    } else {
        counts.map(|m| count(m, status)).unwrap_or_default()
    };
    let context = json!({"revision":counters.map(|c|count(c,"revision")).unwrap_or_default(),"counts":counts.unwrap_or(&Document::new())});
    Ok(json!({"items":items,"nextCursor":next,"total":total,"context":context}))
}

pub async fn events(
    db: &Database,
    user: &Document,
    size: i32,
    cursor: Option<&str>,
) -> Result<Value, StatusCode> {
    let opts = feed_event_options(db, user, None)
        .await
        .map_err(|_| STORAGE)?;
    let start = match cursor.filter(|s| !s.trim().is_empty()) {
        Some(id) => opts.iter().position(|o| o.event.id == id).ok_or(BAD)? + 1,
        None => 0,
    };
    let end = opts.len().min(start + size.clamp(1, 50) as usize);
    let next = (end < opts.len()).then(|| &opts[end - 1].event.id);
    Ok(json!({"items":&opts[start..end],"total":opts.len(),"nextCursor":next}))
}
