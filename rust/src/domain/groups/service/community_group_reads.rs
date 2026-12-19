use crate::domain::groups::{
    api::base_groups::BASE_IDS,
    dto::community_group_dtos::Request,
    mapper::community_group_mapper::{self as mapper, Members, text},
};
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
};
use myscoutee_base::domain::accounts::count;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;
const BUCKETS: [&str; 5] = [
    "hosting",
    "participation",
    "pending",
    "invitations",
    "trash",
];

pub async fn actor(db: &Database, profile: &Document) -> Result<Document, StatusCode> {
    if let Ok(id) = profile.get_str("accountUserId") {
        return db
            .collection::<Document>("users")
            .find_one(doc! {"userId":id})
            .await
            .map_err(|_| STORAGE)?
            .ok_or(StatusCode::UNAUTHORIZED);
    }
    if text(profile, "userId").is_empty() {
        return Err(StatusCode::UNAUTHORIZED);
    }
    Ok(profile.clone())
}

pub(super) async fn memberships(
    db: &Database,
    uid: &str,
    id: Option<&str>,
) -> mongodb::error::Result<HashMap<String, Document>> {
    let mut filter = doc! {"ownerType":"community","userId":uid};
    if let Some(id) = id {
        filter.insert("ownerId", id);
    }
    let mut rows=db.collection::<Document>("activityMembers").find(filter).projection(doc!{"ownerId":1,"userId":1,"status":1,"role":1,"requestKind":1,"communityAction":1,"communityActor":1,"communityUpdates":1,"organizerOnly":1}).await?;
    let mut own = HashMap::new();
    while let Some(m) = rows.try_next().await? {
        if !mapper::bucket(&m).is_empty() {
            own.insert(text(&m, "ownerId").to_owned(), m);
        }
    }
    Ok(own)
}

pub(super) async fn profiles(
    db: &Database,
    uid: &str,
    ids: &[&str],
) -> mongodb::error::Result<HashMap<String, Document>> {
    let mut rows=db.collection::<Document>("users").find(doc!{"accountUserId":uid,"workspaceGroupId":{"$in":ids.to_vec()}}).projection(doc!{"userId":1,"workspaceGroupId":1,"activities":1,"hostTier":1,"impressions.host.unreadCount":1,"impressions.member.unreadCount":1,"paymentRefundsPending":1}).await?;
    let mut result = HashMap::new();
    while let Some(row) = rows.try_next().await? {
        result.insert(text(&row, "workspaceGroupId").to_owned(), row);
    }
    Ok(result)
}

async fn member_counts(
    db: &Database,
    ids: &[&str],
) -> mongodb::error::Result<HashMap<String, Members>> {
    let mut cursor=db.collection::<Document>("activityMembers").aggregate([
 doc!{"$match":{"ownerType":"community","ownerId":{"$in":ids.to_vec()},"status":"accepted"}},
 doc!{"$group":{"_id":"$ownerId","accepted":{"$sum":1},"admin":{"$max":{"$eq":["$role","Admin"]}}}}
 ]).await?;
    let mut result = HashMap::new();
    while let Some(row) = cursor.try_next().await? {
        result.insert(
            text(&row, "_id").to_owned(),
            Members {
                accepted: count(&row, "accepted"),
                has_admin: row.get_bool("admin").unwrap_or(false),
            },
        );
    }
    Ok(result)
}

pub(super) fn counters(actor: &Document, full: bool) -> Value {
    let empty = Document::new();
    let data = actor.get_document("menuCounters").unwrap_or(&empty);
    let mut result = json!({});
    for bucket in BUCKETS {
        let key = format!("groups_{bucket}");
        result[if full { &key } else { bucket }] = json!(count(data, &key));
    }
    result
}

fn group_filter(
    own: &HashMap<String, Document>,
    bucket: &str,
    category: &str,
    id: Option<&str>,
) -> Document {
    if let Some(id) = id {
        return doc! {"_id":id};
    }
    let ids = own
        .iter()
        .filter(|(_, m)| bucket == "explore" || mapper::bucket(m) == bucket)
        .map(|(id, _)| id.as_str())
        .collect::<Vec<_>>();
    let mut filter = match bucket {
        "explore" => {
            doc! {"_id":{"$nin":ids},"visibility":{"$in":["public","private"]},"lifecycleStatus":{"$nin":["deleted","under-review"]},"moderationStatus":{"$in":[null,"accepted"]}}
        }
        "trash" => doc! {"_id":{"$in":ids}},
        _ => doc! {"_id":{"$in":ids},"lifecycleStatus":{"$ne":"deleted"}},
    };
    if !category.trim().is_empty() {
        filter.insert("category", category);
    }
    filter
}

struct Entry {
    group: Document,
    id: String,
    distance: f64,
    base: bool,
}

async fn ordered(
    db: &Database,
    actor: &Document,
    own: &HashMap<String, Document>,
    filter: Document,
    id: Option<&str>,
    order: &str,
) -> Result<(Vec<Entry>, HashMap<String, Document>), StatusCode> {
    let records: Vec<Document> = db
        .collection::<Document>("communityGroups")
        .find(filter)
        .await
        .map_err(|_| STORAGE)?
        .try_collect()
        .await
        .map_err(|_| STORAGE)?;
    if let Some(id) = id
        && !records
            .first()
            .is_some_and(|g| mapper::visible(g, own.get(id).unwrap_or(&Document::new())))
    {
        return Err(StatusCode::NOT_FOUND);
    }
    let mut by_id = HashMap::new();
    if records.is_empty() {
        return Ok((vec![], by_id));
    }
    let owners = records
        .iter()
        .map(|g| text(g, "ownerUserId"))
        .collect::<HashSet<_>>();
    let mut users = db
        .collection::<Document>("users")
        .find(doc! {"userId":{"$in":owners.into_iter().collect::<Vec<_>>()}})
        .projection(doc! {"userId":1,"name":1,"images":{"$slice":1},"locationCoordinates":1})
        .await
        .map_err(|_| STORAGE)?;
    while let Some(u) = users.try_next().await.map_err(|_| STORAGE)? {
        by_id.insert(text(&u, "userId").to_owned(), u);
    }
    let mut rows = Vec::new();
    for g in records {
        let gid = text(&g, "_id");
        let base = BASE_IDS.contains(&gid);
        let owner = by_id.get(text(&g, "ownerUserId"));
        if owner.is_none() && (id.is_none() || !base) {
            continue;
        }
        let distance = owner
            .and_then(|o| crate::domain::accounts::api::profile_distances::distance(o, actor))
            .unwrap_or(f64::MAX);
        rows.push(Entry {
            id: gid.to_owned(),
            group: g,
            distance,
            base,
        });
    }
    if id.is_some() && rows.is_empty() {
        return Err(StatusCode::NOT_FOUND);
    }
    rows.sort_by(|a, b| {
        b.base
            .cmp(&a.base)
            .then_with(|| {
                if order == "distance" {
                    a.distance.total_cmp(&b.distance)
                } else {
                    text(&b.group, "updatedAtIso").cmp(text(&a.group, "updatedAtIso"))
                }
            })
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok((rows, by_id))
}

pub async fn read(
    db: &Database,
    profile: &Document,
    q: Request,
    id: Option<&str>,
    sync: bool,
) -> Result<Value, StatusCode> {
    let actor = actor(db, profile).await?;
    if sync && q.known_items.as_ref().is_none_or(|v| v.len() > 500) {
        return Err(StatusCode::BAD_REQUEST);
    }
    let bucket = q.bucket.as_deref().unwrap_or_default();
    if id.is_none() && bucket != "explore" && !BUCKETS.contains(&bucket) {
        return Err(StatusCode::BAD_REQUEST);
    }
    let order = q
        .sort
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(if bucket == "explore" {
            "distance"
        } else {
            "updated"
        });
    if !matches!(order, "updated" | "distance") {
        return Err(StatusCode::BAD_REQUEST);
    }
    let offset = q
        .cursor
        .as_deref()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or("0")
        .parse::<i32>()
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    if offset < 0 {
        return Err(StatusCode::BAD_REQUEST);
    }
    let uid = text(&actor, "userId");
    let own = memberships(db, uid, id).await.map_err(|_| STORAGE)?;
    let filter = group_filter(&own, bucket, q.category.as_deref().unwrap_or_default(), id);
    let (rows, owners) = ordered(db, &actor, &own, filter, id, order).await?;
    let total = rows.len();
    let limit = q.limit.unwrap_or(0).clamp(1, 50) as usize;
    let first = total.min(offset as usize);
    let mut end = total.min(first + limit);
    let mut known = HashMap::new();
    let mut removed = vec![];
    if sync {
        let items = q.known_items.as_deref().unwrap_or_default();
        for item in items {
            known.insert(item.id.as_str(), item.revision.as_str());
        }
        end = (known.len() + limit).min(500);
        let mut present = HashSet::new();
        for (i, row) in rows.iter().enumerate() {
            present.insert(row.id.as_str());
            if q.tail_id.as_ref() == Some(&row.id) {
                end = i + 1
            }
        }
        for item in items {
            if present.insert(&item.id) {
                removed.push(item.id.as_str())
            }
        }
    }
    let selected = rows
        .iter()
        .enumerate()
        .filter(|(i, row)| (first..end).contains(i) || known.contains_key(row.id.as_str()))
        .map(|(_, row)| row)
        .collect::<Vec<_>>();
    let ids = selected.iter().map(|e| e.id.as_str()).collect::<Vec<_>>();
    let mut items = vec![];
    if !ids.is_empty() {
        let spaces = profiles(db, uid, &ids).await.map_err(|_| STORAGE)?;
        let counts = member_counts(db, &ids).await.map_err(|_| STORAGE)?;
        let empty = Document::new();
        let none = Members::default();
        for row in selected {
            let item = mapper::group(
                &row.group,
                owners.get(text(&row.group, "ownerUserId")),
                &actor,
                own.get(&row.id).unwrap_or(&empty),
                spaces.get(&row.id).unwrap_or(&empty),
                counts.get(&row.id).unwrap_or(&none),
                if id.is_some() {
                    counters(&actor, true)
                } else {
                    json!({})
                },
            );
            if id.is_some() {
                return Ok(item);
            }
            if !sync || item["revision"].as_str() != known.get(row.id.as_str()).copied() {
                items.push(mapper::summary(item));
            }
        }
    }
    if sync {
        return Ok(json!({"upserts":items,"removedIds":removed,"total":total}));
    }
    Ok(
        json!({"items":items,"total":total,"nextCursor":(end<total).then(||end.to_string()),"context":counters(&actor,false)}),
    )
}

pub async fn moderation_detail(db: &Database, id: &str) -> Result<Value, StatusCode> {
    let g = super::community_group_actions::action_group(db, id).await?;
    let uid = text(&g, "ownerUserId");
    let owner = db
        .collection::<Document>("users")
        .find_one(doc! {"userId":uid})
        .await
        .map_err(|_| STORAGE)?
        .ok_or(StatusCode::NOT_FOUND)?;
    let own = memberships(db, uid, Some(id)).await.map_err(|_| STORAGE)?;
    let spaces = profiles(db, uid, &[id]).await.map_err(|_| STORAGE)?;
    let counts = member_counts(db, &[id]).await.map_err(|_| STORAGE)?;
    let empty = Document::new();
    Ok(mapper::group(
        &g,
        Some(&owner),
        &owner,
        own.get(id).unwrap_or(&empty),
        spaces.get(id).unwrap_or(&empty),
        counts.get(id).unwrap_or(&Members::default()),
        counters(&owner, true),
    ))
}
