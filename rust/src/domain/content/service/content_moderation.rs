use crate::domain::groups::api::base_groups::BASE_IDS;
use axum::http::StatusCode;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
};
use myscoutee_base::common::iso;
use serde_json::{Value, json};
use time::OffsetDateTime;
pub(super) async fn state(
    db: &Database,
    group: Option<&str>,
    queue: bool,
) -> mongodb::error::Result<Document> {
    let id = group
        .map(|v| format!("group:{v}"))
        .unwrap_or_else(|| "global".to_owned());
    let mut categories = vec!["asset", "event", "feed"];
    if group.is_none() {
        categories.push("group")
    }
    let mut fields = doc! {"revision":1,"settings":1,"counts":1};
    if queue {
        fields.insert("pending", 1);
    }
    let Some(row) = db
        .collection::<Document>(STATES)
        .find_one(doc! {"_id":&id})
        .projection(fields)
        .await?
    else {
        return Ok(
            doc! {"_id":id,"revision":0i64,"settings":{"enabled":false,"autoApprove":false,"delayMinutes":0,"categories":categories},"counts":{}},
        );
    };
    Ok(row)
}

pub async fn snapshot(db: &Database, group: Option<&str>) -> mongodb::error::Result<Value> {
    let row = state(db, group, false).await?;
    Ok(state_snapshot(&row))
}
fn state_snapshot(row: &Document) -> Value {
    let mut settings = row.get_document("settings").cloned().unwrap_or_default();
    settings.remove("_class");
    let counts = row.get_document("counts").cloned().unwrap_or_default();
    let pending = counts
        .values()
        .filter_map(Bson::as_document)
        .filter_map(|v| v.get("under-review"))
        .map(|n| {
            n.as_i64()
                .or_else(|| n.as_i32().map(i64::from))
                .unwrap_or_default()
        })
        .sum::<i64>();
    json!({"revision":number(row,"revision"),"settings":settings,"counts":counts,"pendingCount":pending})
}

const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;

pub(super) fn number(d: &Document, key: &str) -> i64 {
    d.get_i64(key)
        .or_else(|_| d.get_i32(key).map(i64::from))
        .unwrap_or_default()
}

async fn project_group(
    db: &Database,
    id: &str,
    field: &str,
    version: i64,
    mut values: Document,
) -> Result<(), StatusCode> {
    let filter = doc! {"_id":id,"$or":[{field:{"$lt":version}},{field:{"$exists":false}}]};
    values.insert(field, version);
    db.collection::<Document>("communityGroups")
        .update_one(filter, doc! {"$set":values,"$inc":{"version":1i64}})
        .await
        .map_err(|_| STORAGE)?;
    Ok(())
}

pub(super) use myscoutee_base::common::duplicate_key as duplicate;

async fn project_moderation(db: &Database, item: &Document) -> Result<(), StatusCode> {
    let source = item.get_str("sourceId").map_err(|_| STORAGE)?;
    let status = item.get_str("status").map_err(|_| STORAGE)?;
    let version = number(item, "version");
    match item.get_str("category") {
        Ok("group") => {
            project_group(
                db,
                source,
                "moderationVersion",
                version,
                doc! {"moderationStatus":status},
            )
            .await
        }
        Ok("asset") => {
            crate::common::config::mongo::mongo_status_updates::apply_moderation(
                db, "assets", "assetId", source, version, status,
            )
            .await
            .map_err(|_| STORAGE)?;
            crate::domain::accounts::service::user_activity_counters::refresh_asset_counters(
                db,
                item.get_str("ownerUserId").map_err(|_| STORAGE)?,
            )
            .await
            .map_err(|_| STORAGE)
        }
        Ok("event") => {
            crate::common::config::mongo::mongo_status_updates::apply_moderation(
                db, "events", "sourceId", source, version, status,
            )
            .await
            .map_err(|_| STORAGE)?;
            crate::domain::accounts::service::user_activity_counters::refresh_event_source_counters(
                db, source,
            )
            .await
        }
        _ => Err(STORAGE),
    }
}

pub(super) struct Publication {
    pub item: Document,
    pub counts: Option<Document>,
}

async fn apply_item(db: &Database, item: Document) -> Result<Publication, StatusCode> {
    let counts = if item.get_str("category") == Ok("feed") {
        Some(super::content_statistics::project_feed(db, &item).await?)
    } else {
        project_moderation(db, &item).await?;
        None
    };
    Ok(Publication { item, counts })
}

async fn publish_content(
    db: &Database,
    state_id: &str,
    item: Document,
) -> Result<Publication, StatusCode> {
    commit_content(db, state_id, item, None).await
}
async fn commit_content(
    db: &Database,
    state_id: &str,
    item: Document,
    notify: Option<(&Review<'_>, &Document)>,
) -> Result<Publication, StatusCode> {
    let id = item.get_str("_id").map_err(|_| STORAGE)?;
    let command = item.get_str("commandId").map_err(|_| STORAGE)?.to_owned();
    // An administrator may already have decided this item.
    if let Err(e) = db
        .collection::<Document>(ITEMS)
        .replace_one(doc! {"_id":id,"$or":[{"version":{"$lte":item.get("version")}},{"version":{"$exists":false}}]}, &item)
        .upsert(true)
        .await
        && !duplicate(&e)
    {
        return Err(STORAGE);
    }
    let result = apply_item(db, item).await?;
    if let Ok(group) = result.item.get_str("workspaceGroupId") {
        let current = snapshot(db, Some(group)).await.map_err(|_| STORAGE)?;
        project_group(
            db,
            group,
            "moderationQueueRevision",
            current["revision"].as_i64().ok_or(STORAGE)?,
            doc! {"moderationPending":current["pendingCount"].as_i64().ok_or(STORAGE)?},
        )
        .await?;
    }
    if let Some((review, mutation)) = notify {
        review.send(&result.item, mutation).await?;
    }
    db.collection::<Document>(STATES)
        .update_one(
            doc! {"_id":state_id,"pending.commandId":&command},
            doc! {"$pull":{"pending":{"commandId":command}},"$inc":{"revision":1i64}},
        )
        .await
        .map_err(|_| STORAGE)?;
    Ok(result)
}

pub async fn register_group(db: &Database, g: &Document) -> Result<(), StatusCode> {
    let source = g.get_str("_id").map_err(|_| STORAGE)?;
    let scope = match g.get_str("groupType") {
        Ok("work") => Some(BASE_IDS[0]),
        Ok("community") => Some(BASE_IDS[1]),
        _ => None,
    };
    register_content(
        db,
        "group",
        source,
        scope,
        g.get("ownerUserId"),
        g.get("name"),
        g.get("imageUrl"),
    )
    .await
    .map(|_| ())
}

pub async fn register_asset(db: &Database, asset: &Document) -> Result<(), StatusCode> {
    let source = asset.get_str("assetId").map_err(|_| STORAGE)?;
    let scope = asset
        .get_str("workspaceGroupId")
        .ok()
        .filter(|s| !s.is_empty());
    register_content(
        db,
        "asset",
        source,
        scope,
        asset.get("ownerUserId"),
        asset.get("title"),
        asset.get("imageUrl"),
    )
    .await
    .map(|_| ())
}

pub async fn register_event(db: &Database, event: &Document) -> Result<(), StatusCode> {
    let source = event.get_str("sourceId").map_err(|_| STORAGE)?;
    let owner = event.get_str("creatorUserId").unwrap_or_default();
    let profile = db
        .collection::<Document>("users")
        .find_one(doc! {"userId":owner})
        .projection(doc! {"workspaceGroupId":1})
        .await
        .map_err(|_| STORAGE)?;
    let scope = profile
        .as_ref()
        .and_then(|u| u.get_str("workspaceGroupId").ok())
        .filter(|s| !s.is_empty());
    register_content(
        db,
        "event",
        source,
        scope,
        event.get("creatorUserId"),
        event.get("title"),
        event.get("imageUrl"),
    )
    .await
    .map(|_| ())
}

pub(super) async fn register_content(
    db: &Database,
    category: &str,
    source: &str,
    scope: Option<&str>,
    owner: Option<&Bson>,
    title: Option<&Bson>,
    image: Option<&Bson>,
) -> Result<Publication, StatusCode> {
    let id = format!("{category}:{source}");
    let command = format!("submit:{id}");
    for _ in 0..10 {
        let current = state(db, scope, true).await.map_err(|_| STORAGE)?;
        let state_id = current.get_str("_id").map_err(|_| STORAGE)?;
        let revision = number(&current, "revision");
        let pending = current
            .get_array("pending")
            .map(Vec::as_slice)
            .unwrap_or_default();
        for mutation in pending.iter().filter_map(Bson::as_document) {
            if mutation.get_str("commandId") == Ok(command.as_str()) {
                return publish_content(
                    db,
                    state_id,
                    mutation.get_document("item").map_err(|_| STORAGE)?.clone(),
                )
                .await;
            }
        }
        if let Some(item) = db
            .collection::<Document>(ITEMS)
            .find_one(doc! {"_id":&id})
            .await
            .map_err(|_| STORAGE)?
        {
            if item.get_bool("deleted") == Ok(true) {
                return Err(StatusCode::GONE);
            }
            return apply_item(db, item).await;
        }
        if pending.len() >= 100 {
            return Err(STORAGE);
        }
        let settings = current.get_document("settings").map_err(|_| STORAGE)?;
        let accepted = settings.get_bool("enabled") != Ok(true)
            || (settings.get_bool("autoApprove") == Ok(true)
                && number(settings, "delayMinutes") == 0
                && settings
                    .get_array("categories")
                    .is_ok_and(|v| v.iter().any(|c| c.as_str() == Some(category))));
        let status = if accepted { "accepted" } else { "under-review" };
        let mut item = doc! {"_id":&id,"category":category,"sourceId":source,"ownerUserId":owner,"title":title,"submittedAtIso":iso(OffsetDateTime::now_utc()),"status":status,"version":1i64,"commandId":&command,"reviewedBy":"","reviewedAtIso":"","publiclyVisibleOnce":accepted,"deleted":false};
        if let Some(scope) = scope {
            item.insert("workspaceGroupId", scope);
        }
        if let Some(url) = image.and_then(Bson::as_str) {
            item.insert("imageUrl", url);
        }
        let mutation =
            doc! {"commandId":&command,"item":&item,"adminName":"","adminInitials":"","message":""};
        // Persist the intent and category count in the same revision.
        let field = format!("counts.{category}.{status}");
        let result=db.collection::<Document>(STATES).update_one(doc!{"_id":state_id,"revision":revision},
 doc!{"$setOnInsert":{"settings":settings},"$inc":{"revision":1i64,field:1i64},"$push":{"pending":mutation}}).upsert(revision==0).await;
        match result {
            Err(e) if duplicate(&e) => continue,
            Err(_) => return Err(STORAGE),
            Ok(out) if out.matched_count > 0 || out.upserted_id.is_some() => {
                return publish_content(db, state_id, item).await;
            }
            _ => {}
        }
    }
    Err(StatusCode::CONFLICT)
}

pub(super) async fn remove_feed(
    db: &Database,
    id: &str,
    owner: &str,
    scope: Option<&str>,
) -> Result<Document, StatusCode> {
    let key = format!("feed:{id}");
    let command = format!("remove:{key}");
    let mut scope = scope.map(str::to_owned);
    for _ in 0..10 {
        // Read the state before the item so concurrent decisions invalidate this revision.
        let current = state(db, scope.as_deref(), true)
            .await
            .map_err(|_| STORAGE)?;
        let state_id = current.get_str("_id").map_err(|_| STORAGE)?;
        let revision = number(&current, "revision");
        let pending = current
            .get_array("pending")
            .map(Vec::as_slice)
            .unwrap_or_default();
        for mutation in pending.iter().filter_map(Bson::as_document) {
            let item = mutation.get_document("item").map_err(|_| STORAGE)?;
            if item.get_str("_id") != Ok(key.as_str()) {
                continue;
            }
            if item.get_str("ownerUserId") != Ok(owner) {
                return Err(StatusCode::FORBIDDEN);
            }
            if mutation.get_str("commandId") != Ok(command.as_str()) {
                return Err(StatusCode::CONFLICT);
            }
            return publish_content(db, state_id, item.clone())
                .await?
                .counts
                .ok_or(STORAGE);
        }
        let mut item = db
            .collection::<Document>(ITEMS)
            .find_one(doc! {"_id":&key})
            .await
            .map_err(|_| STORAGE)?
            .ok_or(StatusCode::NOT_FOUND)?;
        if item.get_str("ownerUserId") != Ok(owner) {
            return Err(StatusCode::FORBIDDEN);
        }
        let actual = item
            .get_str("workspaceGroupId")
            .ok()
            .filter(|v| !v.is_empty());
        if actual != scope.as_deref() {
            scope = actual.map(str::to_owned);
            continue;
        }
        if item.get_bool("deleted") == Ok(true) {
            return super::content_statistics::feed_counts(db, owner).await;
        }
        if pending.len() >= 100 {
            return Err(STORAGE);
        }
        let field = format!(
            "counts.feed.{}",
            item.get_str("status").map_err(|_| STORAGE)?
        );
        item.insert("deleted", true);
        item.insert("version", number(&item, "version") + 1);
        item.insert("commandId", &command);
        item.insert("reviewedBy", owner);
        item.insert("reviewedAtIso", iso(OffsetDateTime::now_utc()));
        let mutation =
            doc! {"commandId":&command,"item":&item,"adminName":"","adminInitials":"","message":""};
        let result = db
            .collection::<Document>(STATES)
            .update_one(
                doc! {"_id":state_id,"revision":revision},
                doc! {"$inc":{"revision":1i64,field:-1i64},"$push":{"pending":mutation}},
            )
            .await
            .map_err(|_| STORAGE)?;
        if result.matched_count > 0 {
            return publish_content(db, state_id, item)
                .await?
                .counts
                .ok_or(STORAGE);
        }
    }
    Err(StatusCode::CONFLICT)
}
use super::super::{
    dto::content_moderation_dtos::SaveSettings, mapper::photo_feed::feed_post,
    repository::photo_feed::POSTS,
};
use crate::domain::{
    assets::service::assets, events::service::activities_events,
    groups::service::community_group_reads,
};
use futures_util::TryStreamExt;
use mongodb::{bson, options::ReturnDocument};
pub(super) const ITEMS: &str = "contentModerationItems";
pub(super) const STATES: &str = "contentModerationState";
const BAD: StatusCode = StatusCode::BAD_REQUEST;

fn valid_category(group: Option<&str>, key: &str) -> bool {
    matches!(key, "asset" | "event" | "feed")
        || key == "group" && group.is_none_or(|id| BASE_IDS.contains(&id))
}
fn valid_status(status: &str) -> bool {
    matches!(status, "under-review" | "accepted" | "rejected" | "blocked")
}

fn item_dto(row: &Document) -> Value {
    let mut value = json!({"id":row.get("_id"),"deleted":row.get_bool("deleted")==Ok(true)});
    for k in [
        "category",
        "sourceId",
        "ownerUserId",
        "title",
        "imageUrl",
        "submittedAtIso",
        "status",
        "version",
        "commandId",
        "reviewedBy",
        "reviewedAtIso",
        "publiclyVisibleOnce",
        "workspaceGroupId",
    ] {
        value[k] = json!(row.get(k));
    }
    value
}

pub async fn page(
    db: &Database,
    group: Option<&str>,
    category: &str,
    status: &str,
    cursor: Option<&str>,
    size: i32,
) -> Result<Value, StatusCode> {
    if !valid_status(status) || category != "all" && !valid_category(group, category) {
        return Err(BAD);
    }
    let mut filter = doc! {"workspaceGroupId":group,"deleted":{"$ne":true},"status":status};
    if category != "all" {
        filter.insert("category", category);
    }
    if let Some(after) = cursor.filter(|c| !c.trim().is_empty()) {
        filter.insert("_id", doc! {"$gt":after});
    }
    let limit = size.clamp(1, 50) as usize;
    let mut rows = db
        .collection::<Document>(ITEMS)
        .find(filter)
        .sort(doc! {"_id":1})
        .limit((limit + 1) as i64)
        .await
        .map_err(|_| STORAGE)?;
    let mut items = Vec::with_capacity(limit);
    let mut next = Value::Null;
    while let Some(row) = rows.try_next().await.map_err(|_| STORAGE)? {
        if items.len() == limit {
            next = items
                .last()
                .and_then(|v: &Value| v.get("id"))
                .cloned()
                .ok_or(STORAGE)?;
            break;
        }
        items.push(item_dto(&row));
    }
    let snap = snapshot(db, group).await.map_err(|_| STORAGE)?;
    let total = ["asset", "event", "feed", "group"]
        .into_iter()
        .filter(|k| category == "all" || *k == category)
        .map(|k| snap["counts"][k][status].as_i64().unwrap_or_default())
        .sum::<i64>();
    let mut value = json!({"total":total,"nextCursor":next});
    value["items"] = Value::Array(items);
    value["snapshot"] = snap;
    Ok(value)
}

pub async fn save_settings(
    db: &Database,
    group: Option<&str>,
    q: SaveSettings,
) -> Result<Value, StatusCode> {
    let mut settings = q.settings.ok_or(BAD)?;
    if !(0..=43200).contains(&settings.delay_minutes) {
        return Err(BAD);
    }
    let mut unique = Vec::with_capacity(4);
    for key in settings.categories.take().ok_or(BAD)? {
        if !valid_category(group, &key) {
            return Err(BAD);
        }
        if !unique.contains(&key) {
            unique.push(key)
        }
    }
    settings.categories = Some(unique);
    let id = group
        .map(|v| format!("group:{v}"))
        .unwrap_or_else(|| "global".into());
    let change = doc! {"$set":{"settings":bson::to_document(&settings).map_err(|_|BAD)?},"$inc":{"revision":1i64},"$setOnInsert":{"counts":{},"pending":[]}};
    let result = db
        .collection::<Document>(STATES)
        .find_one_and_update(doc! {"_id":id,"revision":q.expected_revision}, change)
        .projection(doc! {"settings":1,"counts":1,"revision":1})
        .upsert(q.expected_revision == 0)
        .return_document(ReturnDocument::After)
        .await;
    match result {
        Ok(Some(row)) => Ok(state_snapshot(&row)),
        Ok(None) => Err(StatusCode::CONFLICT),
        Err(e) if duplicate(&e) => Err(StatusCode::CONFLICT),
        Err(_) => Err(STORAGE),
    }
}
async fn scoped_item(db: &Database, group: Option<&str>, id: &str) -> Result<Document, StatusCode> {
    db.collection::<Document>(ITEMS)
        .find_one(doc! {"_id":id,"workspaceGroupId":group,"deleted":{"$ne":true}})
        .await
        .map_err(|_| STORAGE)?
        .ok_or(StatusCode::NOT_FOUND)
}

pub async fn detail(db: &Database, group: Option<&str>, id: &str) -> Result<Value, StatusCode> {
    if group.is_none()
        && let Some(source) = id.strip_prefix("group:")
    {
        return community_group_reads::moderation_detail(db, source).await;
    }
    let row = scoped_item(db, group, id).await?;
    let source = row.get_str("sourceId").map_err(|_| STORAGE)?;
    match row.get_str("category") {
        Ok("group") => community_group_reads::moderation_detail(db, source).await,
        Ok("asset") => Ok(json!(
            assets::moderation_detail(db, source)
                .await
                .map_err(|_| STORAGE)?
        )),
        Ok("event") => {
            let owner = row.get_str("ownerUserId").map_err(|_| STORAGE)?;
            let event = activities_events::moderation_detail(db, source, owner)
                .await
                .map_err(|_| STORAGE)?
                .ok_or(StatusCode::NOT_FOUND)?;
            Ok(json!(event))
        }
        Ok("feed") => {
            let post = db
                .collection::<Document>(POSTS)
                .find_one(doc! {"_id":source})
                .await
                .map_err(|_| STORAGE)?
                .ok_or(StatusCode::NOT_FOUND)?;
            Ok(feed_post(&post, post.get("moderationStatus"), None))
        }
        _ => Err(StatusCode::NOT_FOUND),
    }
}
use super::super::dto::content_moderation_dtos::{Decision, Reviewer};
use crate::domain::chat::service::support_conversation::send_admin_support_message;
use myscoutee_base::{common::redis::Client, domain::chat::controller::chats::ChatState};

pub struct Review<'a> {
    pub db: &'a Database,
    pub chats: &'a ChatState,
    pub redis: &'a Client,
    pub demo: bool,
}
impl Review<'_> {
    async fn send(&self, item: &Document, mutation: &Document) -> Result<(), StatusCode> {
        let message = mutation.get_str("message").unwrap_or_default();
        if message.trim().is_empty() {
            return Ok(());
        }
        let id = item.get_str("ownerUserId").map_err(|_| STORAGE)?;
        let target = self
            .db
            .collection::<Document>("users")
            .find_one(doc! {"userId":id})
            .await
            .map_err(|_| STORAGE)?
            .ok_or(StatusCode::NOT_FOUND)?;
        let command = item.get_str("commandId").map_err(|_| STORAGE)?;
        let notice = doc! {"adminUserId":item.get("reviewedBy"),"adminName":mutation.get("adminName"),"adminInitials":mutation.get("adminInitials"),"text":message,"id":format!("content-moderation:{command}")};
        let chat = self
            .chats
            .clone()
            .for_profile(self.db, self.redis, self.demo, &target);
        send_admin_support_message(&chat, &target, &notice, "warned").await?;
        Ok(())
    }
    pub(super) async fn publish(
        &self,
        state_id: &str,
        mut mutation: Document,
    ) -> Result<Document, StatusCode> {
        let Some(Bson::Document(item)) = mutation.remove("item") else {
            return Err(STORAGE);
        };
        let result = commit_content(self.db, state_id, item, Some((self, &mutation))).await?;
        Ok(result.item)
    }

    pub async fn decide(
        &self,
        group: Option<&str>,
        id: &str,
        q: Decision,
        actor: Reviewer,
    ) -> Result<Value, StatusCode> {
        let item = self.change(group, id, q, &actor, false).await?;
        let snap = snapshot(self.db, group).await.map_err(|_| STORAGE)?;
        Ok(json!({"item":item_dto(&item),"snapshot":snap}))
    }
    pub(super) async fn change(
        &self,
        group: Option<&str>,
        id: &str,
        q: Decision,
        actor: &Reviewer,
        releasing: bool,
    ) -> Result<Document, StatusCode> {
        let status = q.status.as_str();
        let command = q.command_id.as_str();
        let message = q.message.as_deref().unwrap_or_default().trim();
        if !valid_status(status)
            || command.trim().is_empty()
            || command.encode_utf16().count() > 100
            || message.encode_utf16().count() > 1000
        {
            return Err(BAD);
        }
        let message = if matches!(status, "rejected" | "blocked") {
            message
        } else {
            ""
        };
        for _ in 0..10 {
            let current = state(self.db, group, true).await.map_err(|_| STORAGE)?;
            let state_id = current.get_str("_id").map_err(|_| STORAGE)?;
            let revision = number(&current, "revision");
            let settings = current.get_document("settings").map_err(|_| STORAGE)?;
            let pending = current
                .get_array("pending")
                .map(Vec::as_slice)
                .unwrap_or_default();
            let mut item = scoped_item(self.db, group, id).await?;
            for mutation in pending.iter().filter_map(Bson::as_document) {
                if mutation
                    .get_document("item")
                    .ok()
                    .and_then(|i| i.get_str("_id").ok())
                    != Some(id)
                {
                    continue;
                }
                if mutation.get_str("commandId") != Ok(command) {
                    return Err(StatusCode::CONFLICT);
                }
                return self.publish(state_id, mutation.clone()).await;
            }
            if item.get_str("commandId") == Ok(command) {
                return Ok(item);
            }
            if number(&item, "version") != q.expected_version {
                return Err(StatusCode::CONFLICT);
            }
            let enabled = settings.get_bool("enabled") == Ok(true);
            if !enabled && status != "accepted" || releasing && enabled {
                return Err(StatusCode::CONFLICT);
            }
            let category = item.get_str("category").map_err(|_| BAD)?;
            let prior = item.get_str("status").map_err(|_| BAD)?;
            if !valid_category(None, category) || !valid_status(prior) {
                return Err(BAD);
            }
            let public = item.get_bool("publiclyVisibleOnce") == Ok(true)
                || matches!(prior, "accepted" | "blocked");
            if status == "rejected" && public || status == "blocked" && !public {
                return Err(BAD);
            }
            if pending.len() >= 100 {
                return Err(STORAGE);
            }
            let mut delta = doc! {"revision":1i64};
            if prior != status {
                delta.insert(format!("counts.{category}.{prior}"), -1i64);
                delta.insert(format!("counts.{category}.{status}"), 1i64);
            }
            item.insert("version", q.expected_version + 1);
            item.insert("status", status);
            item.insert("commandId", command);
            item.insert("reviewedBy", &actor.id);
            item.insert("reviewedAtIso", iso(OffsetDateTime::now_utc()));
            item.insert("publiclyVisibleOnce", public || status == "accepted");
            item.insert("deleted", false);
            let mutation = doc! {"commandId":command,"item":item,"adminName":&actor.name,"adminInitials":&actor.initials,"message":message};
            let change = doc! {"$inc":delta,"$push":{"pending":&mutation},"$setOnInsert":{"settings":settings}};
            match self
                .db
                .collection::<Document>(STATES)
                .update_one(doc! {"_id":state_id,"revision":revision}, change)
                .upsert(revision == 0)
                .await
            {
                Err(e) if duplicate(&e) => continue,
                Err(_) => return Err(STORAGE),
                Ok(result) if result.matched_count > 0 || result.upserted_id.is_some() => {
                    return self.publish(state_id, mutation).await;
                }
                _ => {}
            }
        }
        Err(StatusCode::CONFLICT)
    }
}
