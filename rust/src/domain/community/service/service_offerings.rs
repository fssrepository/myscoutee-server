use crate::domain::groups::api::base_groups::BASE_IDS;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
    error::Result,
};
use myscoutee_base::common::mongo_id;
use std::collections::{HashMap, HashSet};

pub async fn visible_metadata(
    db: &Database,
    actor: &str,
    ids: HashSet<String>,
) -> Result<HashMap<String, Document>> {
    let mut out = HashMap::new();
    if ids.is_empty() {
        return Ok(out);
    }
    let keys = ids.iter().map(|id| mongo_id::value(id)).collect::<Vec<_>>();
    let filter = doc! {"_id":{"$in":keys},"baseGroupId":BASE_IDS[1],"$or":[{"status":"published"},{"ownerAccountId":actor},{"staffAccountIds":actor}]};
    let mut rows = db
        .collection::<Document>("serviceOfferings")
        .find(filter)
        .projection(doc! {"title":1,"imageUrls":1})
        .await?;
    while let Some(row) = rows.try_next().await? {
        let id = match row.get("_id") {
            Some(Bson::ObjectId(id)) => id.to_hex(),
            Some(Bson::String(s)) => s.clone(),
            _ => continue,
        };
        out.insert(id, row);
    }
    Ok(out)
}

use super::{community_case_counter_work::text, community_cases::case_page};
use crate::domain::{
    accounts::api::profile_distances::distance, affinity::api::account_ratings::scores_given,
    community::dto::service_offering::ServiceOffering,
};
use axum::http::StatusCode;
use myscoutee_base::domain::accounts::profile_strings;
use serde_json::{Value, json};
const OFFERINGS: &str = "serviceOfferings";
const GROUP: &str = BASE_IDS[1];
const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;
const BAD: StatusCode = StatusCode::BAD_REQUEST;
const MISSING: StatusCode = StatusCode::NOT_FOUND;
type Response<T> = std::result::Result<T, StatusCode>;

fn valid_distance(value: Option<f64>) -> bool {
    value.is_none_or(|d| (1.0..=20000.).contains(&d))
}
fn inactive(profile: &Document) -> bool {
    matches!(
        text(profile, "profileStatus"),
        "inactive" | "blocked" | "deleted"
    )
}

async fn discovery_profiles(db: &Database, ids: Vec<String>) -> Result<HashMap<String, Document>> {
    let fields = doc! {"userId":1,"accountUserId":1,"name":1,"images":{"$slice":1},"profileStatus":1,"locationCoordinates":1,"languages":1};
    let mut users = db
        .collection::<Document>("users")
        .find(doc! {"workspaceGroupId":GROUP,"accountUserId":{"$in":ids}})
        .projection(fields)
        .await?;
    let mut profiles = HashMap::new();
    while let Some(p) = users.try_next().await? {
        profiles.insert(text(&p, "accountUserId").to_owned(), p);
    }
    Ok(profiles)
}

fn item(
    service: &ServiceOffering,
    actor: &str,
    owner: &Document,
    distance: Option<f64>,
    score: f64,
) -> Value {
    let avatar = owner.get_array("images").ok().and_then(|a| a.first());
    json!({"service":service,"ownerUserId":owner.get("userId"),"ownerName":owner.get("name"),"ownerAvatarUrl":avatar,
 "distanceKm":distance,"viewerRating":score,"canManage":actor==service.owner_account_id})
}
pub(super) async fn visible(db: &Database, actor: &str, id: &str) -> Response<ServiceOffering> {
    let filter = doc! {"_id":mongo_id::value(id),"baseGroupId":GROUP,"$or":[{"status":"published"},{"ownerAccountId":actor}]};
    db.collection::<ServiceOffering>(OFFERINGS)
        .find_one(filter)
        .await
        .map_err(|_| STORAGE)?
        .ok_or(MISSING)
}
pub async fn detail(db: &Database, actor: &str, id: &str) -> Response<Value> {
    let service = visible(db, actor, id).await?;
    let profiles = discovery_profiles(db, vec![actor.to_owned(), service.owner_account_id.clone()])
        .await
        .map_err(|_| STORAGE)?;
    let viewer = profiles.get(actor).ok_or(MISSING)?;
    let owner = profiles.get(&service.owner_account_id).ok_or(MISSING)?;
    if actor != service.owner_account_id && inactive(owner) {
        return Err(MISSING);
    }
    let uid = text(owner, "userId");
    let scores = scores_given(db, text(viewer, "userId"), vec![uid.to_owned()])
        .await
        .map_err(|_| STORAGE)?;
    Ok(item(
        &service,
        actor,
        owner,
        distance(owner, viewer),
        scores.get(uid).copied().unwrap_or_default(),
    ))
}

pub struct Query {
    pub scope: String,
    pub status: String,
    pub category: String,
    pub search: String,
    pub max_distance_km: Option<f64>,
    pub ids: Option<Vec<String>>,
    pub cursor: Option<String>,
    pub size: Option<String>,
}
struct Candidate {
    id: String,
    updated: String,
    owner: String,
    distance: Option<f64>,
}
pub async fn page(db: &Database, actor: &str, q: Query) -> Response<Value> {
    let (page, limit) = case_page(q.cursor.as_deref(), q.size.as_deref())?;
    if !matches!(q.scope.as_str(), "own" | "all" | "discover")
        || !matches!(q.status.as_str(), "draft" | "published" | "trash")
        || !valid_distance(q.max_distance_km)
        || q.ids.as_ref().is_some_and(|ids| ids.len() > 100)
    {
        return Err(BAD);
    }
    let mut filter = doc! {"baseGroupId":GROUP,"status":"published"};
    let discover = q.scope == "discover";
    if q.scope == "own" {
        filter.insert("status", q.status);
        filter.insert("ownerAccountId", actor);
    }
    if discover {
        filter.insert("ownerAccountId", doc! {"$ne":actor});
    }
    if !q.category.trim().is_empty() {
        filter.insert("category", q.category);
    }
    if let Some(ids) = q.ids {
        filter.insert(
            "_id",
            doc! {"$in":ids.iter().map(|id|mongo_id::value(id)).collect::<Vec<_>>()},
        );
    }
    // Avoid materializing pricing and slot definitions before the distance sort.
    let mut projection = doc! {"ownerAccountId":1,"updatedAtIso":1};
    if discover {
        projection.insert("maxDistanceKm", 1);
        projection.insert("languages", 1);
    }
    let needle = q.search.trim().to_lowercase();
    if !needle.is_empty() {
        projection.insert("title", 1);
        projection.insert("description", 1);
    }
    let services = db.collection::<ServiceOffering>(OFFERINGS);
    let mut rows = services
        .find(filter.clone())
        .projection(projection)
        .await
        .map_err(|_| STORAGE)?;
    let mut candidates = Vec::new();
    let mut ids = HashSet::from([actor.to_owned()]);
    while let Some(v) = rows.try_next().await.map_err(|_| STORAGE)? {
        if !needle.is_empty() {
            let title = v.title.as_deref().unwrap_or_default();
            let desc = v.description.as_deref().unwrap_or_default();
            if !format!("{title}\n{desc}").to_lowercase().contains(&needle) {
                continue;
            }
        }
        ids.insert(v.owner_account_id.clone());
        candidates.push(v);
    }
    let profiles = discovery_profiles(db, ids.into_iter().collect())
        .await
        .map_err(|_| STORAGE)?;
    let viewer = profiles.get(actor).ok_or(MISSING)?;
    let languages = profile_strings(viewer, "languages");
    let mut matches = Vec::new();
    for v in candidates {
        let Some(owner) = profiles.get(&v.owner_account_id).filter(|p| !inactive(p)) else {
            continue;
        };
        let d = distance(owner, viewer);
        let too_far = |limit: f64| d.is_none_or(|value| value > limit);
        if q.max_distance_km.is_some_and(too_far) {
            continue;
        }
        if discover
            && (v.max_distance_km.is_some_and(too_far)
                || v.languages.as_ref().is_some_and(|list| {
                    !list.is_empty() && !list.iter().any(|l| languages.contains(l))
                }))
        {
            continue;
        }
        if let Some(id) = v.id {
            matches.push(Candidate {
                id,
                updated: v.updated_at_iso,
                owner: v.owner_account_id,
                distance: d,
            });
        }
    }
    matches.sort_by(|a, b| {
        let order = if q.scope == "own" {
            b.updated.cmp(&a.updated)
        } else {
            a.distance
                .unwrap_or(f64::INFINITY)
                .total_cmp(&b.distance.unwrap_or(f64::INFINITY))
        };
        order.then_with(|| a.id.cmp(&b.id))
    });
    let start = ((page * limit) as usize).min(matches.len());
    let end = (start + limit as usize).min(matches.len());
    let window = &matches[start..end];
    let mut items = Vec::new();
    if !window.is_empty() {
        let keys = window
            .iter()
            .map(|v| mongo_id::value(&v.id))
            .collect::<Vec<_>>();
        filter.insert("_id", doc! {"$in":keys});
        let mut full = services.find(filter).await.map_err(|_| STORAGE)?;
        let mut index = HashMap::new();
        while let Some(row) = full.try_next().await.map_err(|_| STORAGE)? {
            if let Some(id) = &row.id {
                index.insert(id.clone(), row);
            }
        }
        let owners = window
            .iter()
            .map(|m| text(&profiles[&m.owner], "userId").to_owned())
            .collect();
        let scores = scores_given(db, text(viewer, "userId"), owners)
            .await
            .map_err(|_| STORAGE)?;
        for m in window {
            if let Some(row) = index
                .get(&m.id)
                .filter(|row| row.owner_account_id == m.owner)
            {
                let owner = &profiles[&m.owner];
                let score = scores
                    .get(text(owner, "userId"))
                    .copied()
                    .unwrap_or_default();
                items.push(item(row, actor, owner, m.distance, score));
            }
        }
    }
    let next = (end < matches.len()).then(|| (page + 1).to_string());
    Ok(json!({"items":items,"total":matches.len(),"nextCursor":next}))
}

use mongodb::bson;
use myscoutee_base::{
    common::{iso, parse_exact_instant},
    domain::media::owned_image_reference,
};
use time::OffsetDateTime;
use uuid::Uuid;
const DENIED: StatusCode = StatusCode::FORBIDDEN;
const CONFLICT: StatusCode = StatusCode::CONFLICT;

fn validate_slots(q: &mut ServiceOffering) -> Response<()> {
    let slots = q
        .slot_templates
        .as_deref()
        .filter(|v| v.len() <= 366)
        .ok_or(BAD)?;
    if !q.slots_enabled {
        q.start_at_iso = None;
        q.end_at_iso = None;
        return Ok(());
    }
    let start = q
        .start_at_iso
        .as_deref()
        .and_then(parse_exact_instant)
        .ok_or(BAD)?;
    let end = q
        .end_at_iso
        .as_deref()
        .and_then(parse_exact_instant)
        .ok_or(BAD)?;
    if end <= start || slots.is_empty() {
        return Err(BAD);
    }
    q.start_at_iso = Some(iso(start));
    q.end_at_iso = Some(iso(end));
    let mut seen = HashSet::new();
    for slot in slots {
        let id = slot
            .id
            .as_deref()
            .filter(|id| !id.trim().is_empty())
            .ok_or(BAD)?;
        if !seen.insert(id)
            || slot
                .start_at
                .as_deref()
                .and_then(parse_exact_instant)
                .is_none()
            || slot
                .sub_event_definitions
                .as_ref()
                .is_some_and(|defs| !defs.is_empty())
        {
            return Err(BAD);
        }
        if let Some(date) = slot
            .override_date
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            parse_exact_instant(&format!("{date}T00:00:00Z")).ok_or(BAD)?;
        }
    }
    Ok(())
}

pub async fn save(db: &Database, actor: &str, mut q: ServiceOffering) -> Response<Value> {
    let title = q
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.encode_utf16().count() <= 120)
        .ok_or(BAD)?
        .to_owned();
    let description = q
        .description
        .as_deref()
        .filter(|s| s.encode_utf16().count() <= 120)
        .ok_or(BAD)?
        .trim()
        .to_owned();
    if !matches!(
        q.category.as_str(),
        "maintenance"
            | "plumbing"
            | "electrical"
            | "cleaning"
            | "renovation"
            | "fitness"
            | "education"
            | "other"
    ) || !valid_distance(q.max_distance_km)
        || q.image_urls.as_ref().is_none_or(|v| v.len() > 4)
        || !matches!(
            q.frequency.as_str(),
            "One-time" | "Daily" | "Weekly" | "Bi-weekly" | "Monthly" | "Yearly"
        )
        || !(5..=1440).contains(&q.duration_minutes)
    {
        return Err(BAD);
    }
    validate_slots(&mut q)?;
    let languages = q.languages.as_mut().filter(|v| v.len() <= 20).ok_or(BAD)?;
    let mut seen = HashSet::new();
    languages.retain(|v| seen.insert(v.clone()));
    let staff = q
        .staff_account_ids
        .as_mut()
        .filter(|v| !v.is_empty() && v.len() <= 100)
        .ok_or(BAD)?;
    let filter = doc! {"ownerType":"community","ownerId":GROUP,"status":"accepted","userId":{"$in":staff.clone()}};
    let mut members = db
        .collection::<Document>("activityMembers")
        .find(filter)
        .projection(doc! {"userId":1})
        .limit(100)
        .await
        .map_err(|_| STORAGE)?;
    let mut accepted = HashSet::new();
    while let Some(m) = members.try_next().await.map_err(|_| STORAGE)? {
        accepted.insert(text(&m, "userId").to_owned());
    }
    if staff.iter().any(|id| !accepted.contains(id)) {
        return Err(BAD);
    }
    staff.retain(|id| accepted.remove(id));
    q.updated_at_iso = iso(OffsetDateTime::now_utc());
    if let Some(id) = &q.id {
        let old = visible(db, actor, id).await?;
        if old.owner_account_id != actor || old.status == "trash" {
            return Err(DENIED);
        }
        if old.version.is_none() || old.version != q.version {
            return Err(CONFLICT);
        }
        q.created_at_iso = old.created_at_iso;
        q.status = old.status;
    } else {
        q.id = Some(Uuid::new_v4().to_string());
        q.version = None;
        q.created_at_iso = q.updated_at_iso.clone();
        q.status = "draft".into();
    }
    let viewer = discovery_profiles(db, vec![actor.to_owned()])
        .await
        .map_err(|_| STORAGE)?
        .remove(actor)
        .ok_or(MISSING)?;
    if q.image_urls
        .iter()
        .flatten()
        .any(|url| !owned_image_reference(url, text(&viewer, "userId")))
    {
        return Err(BAD);
    }
    q.base_group_id = GROUP.into();
    q.owner_account_id = actor.into();
    q.title = Some(title);
    q.description = Some(description);
    q.source_link = Some(
        q.source_link
            .as_deref()
            .unwrap_or_default()
            .trim()
            .to_owned(),
    );
    persist(db, actor, &viewer, q).await
}

pub async fn action(db: &Database, actor: &str, id: &str, action: &str) -> Response<Value> {
    let mut q = visible(db, actor, id).await?;
    if q.owner_account_id != actor {
        return Err(DENIED);
    }
    q.status = match (action, q.status.as_str()) {
        ("publish", "draft") => "published",
        ("unpublish", "published") | ("restore", "trash") => "draft",
        ("trash", s) if s != "trash" => "trash",
        _ => return Err(BAD),
    }
    .into();
    let viewer = discovery_profiles(db, vec![actor.to_owned()])
        .await
        .map_err(|_| STORAGE)?
        .remove(actor)
        .ok_or(MISSING)?;
    q.updated_at_iso = iso(OffsetDateTime::now_utc());
    persist(db, actor, &viewer, q).await
}

async fn persist(
    db: &Database,
    actor: &str,
    viewer: &Document,
    mut q: ServiceOffering,
) -> Response<Value> {
    use mongodb::error::{ErrorKind, WriteFailure};
    let id = mongo_id::value(q.id.as_deref().ok_or(BAD)?);
    let previous = q.version;
    q.version = Some(previous.map_or(0, |v| v + 1));
    let mut row = bson::to_document(&q).map_err(|_| STORAGE)?;
    row.remove("id");
    row.insert("_id", id.clone());
    let offerings = db.collection::<Document>(OFFERINGS);
    if let Some(version) = previous {
        let filter = doc! {"_id":id,"version":version,"baseGroupId":GROUP,"ownerAccountId":actor};
        let result = offerings
            .replace_one(filter, row)
            .await
            .map_err(|_| STORAGE)?;
        if result.matched_count != 1 {
            return Err(CONFLICT);
        }
    } else {
        offerings
            .insert_one(row)
            .await
            .map_err(|error| match error.kind.as_ref() {
                ErrorKind::Write(WriteFailure::WriteError(e)) if e.code == 11000 => CONFLICT,
                _ => STORAGE,
            })?;
    }
    Ok(item(&q, actor, viewer, distance(viewer, viewer), 0.))
}
