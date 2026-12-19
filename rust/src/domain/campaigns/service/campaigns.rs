use crate::domain::{
    accounts::{api::profile_distances::distance, repository::community_group_profiles::workspace},
    affinity::service::campaign_rating_evidence::{Rating, evidence},
    campaigns::mapper::campaign::{id, item},
};
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
};
use myscoutee_base::{
    common::{iso, mongo_id, parse_exact_instant},
    domain::chat::mapper::chat::text,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use time::OffsetDateTime;
pub(super) const CAMPAIGNS: &str = "campaigns";
const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;
const BAD: StatusCode = StatusCode::BAD_REQUEST;
const DENIED: StatusCode = StatusCode::FORBIDDEN;
const MISSING: StatusCode = StatusCode::NOT_FOUND;
type Response<T> = Result<T, StatusCode>;

pub async fn actor(db: &Database, user: &Document) -> Response<Document> {
    let account = text(user, "accountUserId");
    let group = text(user, "workspaceGroupId");
    if account.is_empty() || group.is_empty() {
        return Err(DENIED);
    }
    let (space, _, selected) = workspace(db, account, group)
        .await
        .map_err(|e| if e == MISSING { DENIED } else { e })?;
    if text(&space, "groupType") != "work" {
        return Err(DENIED);
    }
    Ok(selected)
}
async fn visible(db: &Database, viewer: &Document, key: &str) -> Response<Document> {
    let scope = doc! {"workspaceGroupId":text(viewer,"workspaceGroupId"),"_id":mongo_id::value(key),"$or":[{"ownerUserId":text(viewer,"userId")},{"status":"published"}]};
    db.collection::<Document>(CAMPAIGNS)
        .find_one(scope)
        .await
        .map_err(|_| STORAGE)?
        .ok_or(MISSING)
}
async fn visible_owners(
    db: &Database,
    viewer: &Document,
    ids: Vec<String>,
) -> Response<HashMap<String, Document>> {
    let mut out = HashMap::new();
    if ids.is_empty() {
        return Ok(out);
    }
    let filter = doc! {"workspaceGroupId":text(viewer,"workspaceGroupId"),"userId":{"$in":ids},"$or":[{"userId":text(viewer,"userId")},{"profileStatus":{"$nin":["inactive","blocked","deleted"]}}]};
    let fields = doc! {"userId":1,"name":1,"images":{"$slice":1},"city":1,"locationCoordinates":1};
    let mut rows = db
        .collection::<Document>("users")
        .find(filter)
        .projection(fields)
        .await
        .map_err(|_| STORAGE)?;
    while let Some(row) = rows.try_next().await.map_err(|_| STORAGE)? {
        out.insert(text(&row, "userId").to_owned(), row);
    }
    Ok(out)
}
pub async fn detail(db: &Database, viewer: &Document, key: &str) -> Response<Value> {
    let row = visible(db, viewer, key).await?;
    let uid = text(viewer, "userId");
    let owner = text(&row, "ownerUserId");
    let people = visible_owners(db, viewer, vec![owner.to_owned()]).await?;
    let profile = people.get(owner).ok_or(MISSING)?;
    let votes = if owner == uid {
        HashMap::new()
    } else {
        evidence(db, uid, None, &[key.to_owned()])
            .await
            .map_err(|_| STORAGE)?
            .0
    };
    Ok(item(&row, profile, viewer, votes.get(key)))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Query {
    #[serde(rename = "userId")]
    pub(crate) _user_id: String,
    pub(crate) target_user_id: Option<String>,
    pub(crate) scope: Option<String>,
    pub(crate) status: Option<String>,
    pub(crate) kind: Option<String>,
    pub(crate) category: Option<String>,
    pub(crate) search: Option<String>,
    pub(crate) sort: Option<String>,
    pub(crate) cursor: Option<String>,
    pub(crate) page_size: Option<String>,
}
impl Query {
    fn bounds(&self, total: usize, default: i32) -> Response<(usize, usize, Option<String>)> {
        let start = self
            .cursor
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("0")
            .parse::<i32>()
            .map_err(|_| BAD)?;
        if start < 0 {
            return Err(BAD);
        }
        let size = self
            .page_size
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(str::parse::<i32>)
            .transpose()
            .map_err(|_| BAD)?
            .unwrap_or(default)
            .clamp(1, 50) as usize;
        let from = total.min(start as usize);
        let to = total.min(from + size);
        Ok((from, to, (to < total).then(|| to.to_string())))
    }
}
struct Candidate {
    id: String,
    owner: String,
    updated: String,
    distance: Option<f64>,
}

// Load full campaign documents only for visible members of the requested page.
async fn page_items(
    db: &Database,
    viewer: &Document,
    mut filter: Document,
    owners: &HashMap<String, Document>,
    selected: &[Candidate],
    history: Option<(&HashMap<String, Rating>, &HashMap<String, OffsetDateTime>)>,
) -> Response<Vec<Value>> {
    if selected.is_empty() {
        return Ok(Vec::new());
    }
    let keys = selected
        .iter()
        .map(|m| mongo_id::value(&m.id))
        .collect::<Vec<_>>();
    filter.insert("_id", doc! {"$in":keys});
    let mut records = db
        .collection::<Document>(CAMPAIGNS)
        .find(filter)
        .await
        .map_err(|_| STORAGE)?;
    let mut index = HashMap::new();
    while let Some(r) = records.try_next().await.map_err(|_| STORAGE)? {
        index.insert(id(&r), r);
    }
    let ratings;
    let votes = if let Some((votes, _)) = history {
        votes
    } else {
        let ids = selected.iter().map(|m| m.id.clone()).collect::<Vec<_>>();
        ratings = evidence(db, text(viewer, "userId"), None, &ids)
            .await
            .map_err(|_| STORAGE)?
            .0;
        &ratings
    };
    let mut items = Vec::new();
    for m in selected {
        let Some(row) = index.get(&m.id) else {
            continue;
        };
        if text(row, "ownerUserId") != m.owner {
            continue;
        }
        let value = item(row, &owners[&m.owner], viewer, votes.get(&m.id));
        items.push(if let Some((_, dates)) = history {
            json!({"campaign":value,"lastInteractionAtIso":iso(dates[&m.id])})
        } else {
            value
        });
    }
    Ok(items)
}
pub async fn page(db: &Database, viewer: &Document, q: Query) -> Response<Value> {
    let uid = text(viewer, "userId");
    let mut filter = doc! {"workspaceGroupId":text(viewer,"workspaceGroupId"),"status":"published"};
    match q.scope.as_deref().unwrap_or("own") {
        "" | "own" => {
            filter.insert("ownerUserId", uid);
            filter.insert(
                "status",
                q.status
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("published"),
            );
        }
        "discover" => {
            filter.insert("ownerUserId", doc! {"$ne":uid});
        }
        _ => {}
    }
    if let Some(kind) = q
        .kind
        .as_deref()
        .filter(|s| !s.trim().is_empty() && *s != "both")
    {
        filter.insert("kind", doc! {"$in":[kind,"both"]});
    }
    if let Some(category) = q.category.as_deref().filter(|s| !s.trim().is_empty()) {
        filter.insert("category", category);
    }
    let needle = q
        .search
        .as_deref()
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    let mut fields = doc! {"ownerUserId":1,"updatedAtIso":1};
    if !needle.is_empty() {
        fields.insert("title", 1);
        fields.insert("description", 1);
    }
    let mut cursor = db
        .collection::<Document>(CAMPAIGNS)
        .find(filter.clone())
        .projection(fields)
        .await
        .map_err(|_| STORAGE)?;
    let mut rows = Vec::new();
    let mut ids = HashSet::new();
    while let Some(row) = cursor.try_next().await.map_err(|_| STORAGE)? {
        if !needle.is_empty()
            && !format!("{}\n{}", text(&row, "title"), text(&row, "description"))
                .to_lowercase()
                .contains(&needle)
        {
            continue;
        }
        let owner = text(&row, "ownerUserId").to_owned();
        ids.insert(owner.clone());
        rows.push(Candidate {
            id: id(&row),
            owner,
            updated: text(&row, "updatedAtIso").into(),
            distance: None,
        });
    }
    let owners = visible_owners(db, viewer, ids.into_iter().collect()).await?;
    let by_distance = q.sort.as_deref() == Some("distance");
    rows.retain_mut(|r| {
        let Some(owner) = owners.get(&r.owner) else {
            return false;
        };
        if by_distance {
            r.distance = distance(owner, viewer)
        }
        true
    });
    rows.sort_by(|a, b| {
        let order = if by_distance {
            a.distance
                .unwrap_or(f64::INFINITY)
                .total_cmp(&b.distance.unwrap_or(f64::INFINITY))
        } else {
            b.updated.cmp(&a.updated)
        };
        order.then_with(|| a.id.cmp(&b.id))
    });
    let (from, to, next) = q.bounds(rows.len(), 20)?;
    let items = page_items(db, viewer, filter, &owners, &rows[from..to], None).await?;
    Ok(json!({"items":items,"total":rows.len(),"nextCursor":next}))
}
pub async fn history(db: &Database, viewer: &Document, q: Query) -> Response<Value> {
    let target = q.target_user_id.as_deref().ok_or(BAD)?;
    let uid = text(viewer, "userId");
    let mut owners = visible_owners(db, viewer, vec![target.to_owned()]).await?;
    if !owners.contains_key(target) {
        return Err(MISSING);
    }
    owners.insert(uid.to_owned(), viewer.clone());
    q.bounds(0, 5)?;
    let (votes, mut dates) = evidence(db, uid, Some(target), &[])
        .await
        .map_err(|_| STORAGE)?;
    let filter =
        doc! {"ownerUserId":uid,"channelType":"campaign","memberIds":{"$all":[uid,target]}};
    let mut chats = db
        .collection::<Document>("chats")
        .find(filter)
        .projection(doc! {"ownerId":1,"dateIso":1})
        .await
        .map_err(|_| STORAGE)?;
    while let Some(row) = chats.try_next().await.map_err(|_| STORAGE)? {
        let key = text(&row, "ownerId");
        if key.is_empty() {
            continue;
        }
        if let Some(at) = parse_exact_instant(text(&row, "dateIso")) {
            dates
                .entry(key.to_owned())
                .and_modify(|v| *v = (*v).max(at))
                .or_insert(at);
        }
    }
    let keys = dates
        .keys()
        .map(|id| mongo_id::value(id))
        .collect::<Vec<_>>();
    let filter = doc! {"workspaceGroupId":text(viewer,"workspaceGroupId"),"_id":{"$in":keys},"$or":[{"ownerUserId":uid},{"ownerUserId":target,"status":"published"}]};
    let mut records = db
        .collection::<Document>(CAMPAIGNS)
        .find(filter.clone())
        .projection(doc! {"ownerUserId":1})
        .await
        .map_err(|_| STORAGE)?;
    let mut rows = Vec::new();
    while let Some(row) = records.try_next().await.map_err(|_| STORAGE)? {
        let key = id(&row);
        if dates.contains_key(&key) {
            rows.push(Candidate {
                id: key,
                owner: text(&row, "ownerUserId").into(),
                updated: String::new(),
                distance: None,
            })
        }
    }
    rows.sort_by(|a, b| {
        dates[&b.id]
            .cmp(&dates[&a.id])
            .then_with(|| a.id.cmp(&b.id))
    });
    let (from, to, next) = q.bounds(rows.len(), 5)?;
    let items = page_items(
        db,
        viewer,
        filter,
        &owners,
        &rows[from..to],
        Some((&votes, &dates)),
    )
    .await?;
    Ok(json!({"items":items,"total":rows.len(),"nextCursor":next}))
}

use super::campaign_counter_work::{number, save_result};
use crate::domain::media::api::document_attachments::DocumentAttachment;
use mongodb::bson::{self, Bson};
use myscoutee_base::domain::media::api::owned_image_reference;
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Save {
    pub(crate) id: Option<String>,
    title: String,
    description: String,
    kind: String,
    category: String,
    image_urls: Vec<String>,
    attachments: Option<Vec<DocumentAttachment>>,
    version: Option<i64>,
}
pub async fn save(db: &Database, viewer: &Document, r: Save) -> Response<Value> {
    save_campaign(db, viewer, r, None).await
}

pub async fn create_imported(
    db: &Database,
    viewer: &Document,
    id: &str,
    title: String,
    description: String,
    kind: String,
    category: String,
    image: Option<String>,
) -> Response<()> {
    let request = Save {
        id: None,
        title,
        description,
        kind,
        category,
        image_urls: image.into_iter().collect(),
        attachments: None,
        version: None,
    };
    save_campaign(db, viewer, request, Some(id))
        .await
        .map(|_| ())
}

async fn save_campaign(
    db: &Database,
    viewer: &Document,
    r: Save,
    imported: Option<&str>,
) -> Response<Value> {
    let title = r.title.trim();
    if title.is_empty()
        || title.encode_utf16().count() > 120
        || r.description.encode_utf16().count() > 4000
        || !matches!(r.kind.as_str(), "work" | "business" | "both")
        || !matches!(
            r.category.as_str(),
            "technology" | "creative" | "services" | "education" | "community" | "other"
        )
        || r.image_urls.len() > 4
    {
        return Err(BAD);
    }
    let uid = text(viewer, "userId");
    let now = iso(OffsetDateTime::now_utc());
    let mut old = None;
    let mut row = if let Some(key) = r.id {
        let prev = visible(db, viewer, &key).await?;
        if text(&prev, "ownerUserId") != uid || text(&prev, "status") == "trash" {
            return Err(DENIED);
        }
        if number(&prev, "version") != r.version {
            return Err(StatusCode::CONFLICT);
        }
        let row = doc! {"_id":mongo_id::value(&key),"createdAtIso":text(&prev,"createdAtIso"),"status":text(&prev,"status")};
        old = Some(prev);
        row
    } else {
        doc! {"_id":imported.map(str::to_owned).unwrap_or_else(||Uuid::new_v4().to_string()),"createdAtIso":&now,"status":"draft"}
    };
    let files = r.attachments.unwrap_or_default();
    if r.image_urls
        .iter()
        .any(|url| !owned_image_reference(url, uid))
        || files.len() > 10
    {
        return Err(BAD);
    }
    let existing = old
        .iter()
        .filter_map(|row| row.get_array("attachments").ok())
        .flatten()
        .filter_map(Bson::as_document)
        .map(|d| bson::from_document(d.clone()))
        .collect::<Result<Vec<DocumentAttachment>, _>>()
        .map_err(|_| STORAGE)?;
    if files.iter().any(|file| !file.valid(&[uid], &existing)) {
        return Err(BAD);
    }
    row.extend(doc!{"workspaceGroupId":text(viewer,"workspaceGroupId"),"ownerUserId":uid,"title":title,"description":r.description.trim(),"kind":r.kind,"category":r.category,"imageUrls":r.image_urls,"attachments":bson::to_bson(&files).map_err(|_|STORAGE)?,"updatedAtIso":now});
    if imported.is_some() {
        super::campaign_counter_work::persist(db, row, None).await?;
        return Ok(Value::Null);
    }
    save_result(db, viewer, row, old.as_ref()).await
}
pub async fn action(db: &Database, viewer: &Document, key: &str, action: &str) -> Response<Value> {
    let old = visible(db, viewer, key).await?;
    if text(&old, "ownerUserId") != text(viewer, "userId") {
        return Err(DENIED);
    }
    let next = match (action, text(&old, "status")) {
        ("publish", "draft") => "published",
        ("unpublish", "published") | ("restore", "trash") => "draft",
        ("trash", status) if status != "trash" => "trash",
        _ => return Err(BAD),
    };
    let mut row = old.clone();
    row.insert("status", next);
    row.insert("updatedAtIso", iso(OffsetDateTime::now_utc()));
    save_result(db, viewer, row, Some(&old)).await
}

pub async fn validate_event_campaign(db: &Database, user: &Document, id: &str) -> Response<()> {
    let viewer = actor(db, user).await?;
    let row = visible(db, &viewer, id).await?;
    if text(&row, "ownerUserId") != text(&viewer, "userId") || text(&row, "status") != "published" {
        return Err(DENIED);
    }
    Ok(())
}
