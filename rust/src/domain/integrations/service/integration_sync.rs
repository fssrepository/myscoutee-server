use super::integration_participant_claim::EXTERNAL_IDS;
use crate::{
    common::dto::shared_dtos::MingleConfiguration,
    domain::{
        assets::{
            dto::assets_dtos::{AssetUpsertRequest, AssetWrite},
            service::{
                asset_document::valid_asset_type,
                asset_save::{AssetSave, save_asset},
            },
        },
        campaigns::service::campaigns,
        events::{dto::events_dtos::EventSyncRequest, service::event_sync::sync_event},
    },
};
use axum::{body::Bytes, http::StatusCode};
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
    options::ReturnDocument,
};
use myscoutee_base::{
    common::{iso, parse_exact_instant, redis},
    domain::{
        chat::mapper::chat::text,
        integrations::{
            config::integration_token_authentication_filter::Client,
            service::integration_token::MAX_BATCH,
        },
        media::{S3Store, Storage, Upload},
        notifications::Outbox,
    },
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use time::OffsetDateTime;
use uuid::Uuid;

const BAD: StatusCode = StatusCode::BAD_REQUEST;
const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;
type Response<T> = Result<T, StatusCode>;

pub struct Image {
    pub name: String,
    pub mime: String,
    pub data: Bytes,
}
#[derive(Clone, Copy, PartialEq)]
pub enum Resource {
    Event,
    Asset,
    Campaign,
}
impl Resource {
    fn fields(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Event => ("event", "events", "sourceId"),
            Self::Asset => ("asset", "assets", "assetId"),
            Self::Campaign => ("campaign", "campaigns", "_id"),
        }
    }
}

#[derive(Deserialize)]
pub struct Batch {
    items: Vec<Option<SyncItem>>,
}

// Whitelist the integration inputs. Ownership and the stored ID are assigned here.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SyncItem {
    id: Option<String>,
    r#type: Option<String>,
    title: Option<String>,
    subtitle: Option<String>,
    category: Option<String>,
    city: Option<String>,
    capacity_total: Option<i32>,
    quantity: Option<i32>,
    details: Option<String>,
    source_link: Option<String>,
    routes: Option<Vec<String>>,
    visibility: Option<String>,
    start_at: Option<String>,
    end_at: Option<String>,
    location: Option<String>,
    capacity_min: Option<i32>,
    capacity_max: Option<i32>,
    status: Option<String>,
    topics: Option<Vec<String>>,
    mode: Option<String>,
    mingle_configuration: Option<MingleConfiguration>,
    kind: Option<String>,
    description: Option<String>,
}

fn value(s: &Option<String>) -> &str {
    s.as_deref().unwrap_or_default()
}
fn item_id(s: &Option<SyncItem>) -> String {
    s.as_ref()
        .map(|s| value(&s.id).trim().to_ascii_lowercase())
        .unwrap_or_default()
}
fn valid_id(id: &str) -> bool {
    id.len() == 36 && Uuid::parse_str(id).is_ok_and(|v| v.hyphenated().to_string() == id)
}

impl SyncItem {
    fn validate(
        &self,
        kind: Resource,
        id: &str,
        seen: &mut HashSet<String>,
    ) -> Result<(), &'static str> {
        if !valid_id(id) {
            return Err("id_must_be_uuid");
        }
        if !seen.insert(id.to_owned()) {
            return Err("duplicate_id_in_batch");
        }
        if value(&self.title).trim().is_empty() {
            return Err("title_required");
        }
        match kind {
            Resource::Asset => {
                let key = value(&self.r#type).trim();
                if !valid_asset_type(key) {
                    return Err("valid_type_required");
                }
                if self.capacity_total.unwrap_or_default() < 1 {
                    return Err("capacity_total_must_be_positive");
                }
                if self.quantity.unwrap_or_default() < 1 {
                    return Err("quantity_must_be_positive");
                }
                if key == "Accommodation"
                    && !self.routes.iter().flatten().any(|v| !v.trim().is_empty())
                {
                    return Err("accommodation_location_required");
                }
            }
            Resource::Event => {
                if value(&self.subtitle).trim().is_empty() {
                    return Err("subtitle_required");
                }
                let (Some(start), Some(end)) = (
                    parse_exact_instant(value(&self.start_at).trim()),
                    parse_exact_instant(value(&self.end_at).trim()),
                ) else {
                    return Err("valid_start_and_end_required");
                };
                if end <= start {
                    return Err("end_must_be_after_start");
                }
                if self.capacity_min.is_none_or(|n| n < 0) {
                    return Err("capacity_min_must_be_non_negative");
                }
                if self.capacity_max.is_none() || self.capacity_max < self.capacity_min {
                    return Err("capacity_max_must_not_be_less_than_min");
                }
                let mode = value(&self.mode);
                if !mode.trim().is_empty() && !matches!(mode, "Casual" | "Tournament" | "Mingle") {
                    return Err("invalid_event_mode");
                }
                if let Some(c) = &self.mingle_configuration
                    && (mode != "Mingle"
                        || !matches!(c.group_size, Some(2..=20))
                        || !matches!(c.planned_rounds, Some(1..=100))
                        || !matches!(c.round_duration_minutes, Some(1..=240))
                        || !matches!(c.break_duration_minutes, Some(0..=60))
                        || c.require_gender_balance.is_none())
                {
                    return Err("invalid_mingle_configuration");
                }
            }
            Resource::Campaign => {}
        }
        Ok(())
    }

    fn asset(self, owner: &str, id: &str, image: Option<String>) -> AssetUpsertRequest {
        AssetUpsertRequest {
            user_id: Some(owner.into()),
            asset: Some(AssetWrite {
                id: Some(id.into()),
                r#type: self.r#type,
                title: self.title,
                subtitle: self.subtitle,
                category: self.category,
                city: self.city,
                capacity_total: self.capacity_total,
                quantity: self.quantity,
                details: self.details,
                image_url: image,
                source_link: self.source_link,
                routes: Some(
                    self.routes
                        .unwrap_or_default()
                        .into_iter()
                        .map(Some)
                        .collect(),
                ),
                visibility: self.visibility,
                ..Default::default()
            }),
        }
    }

    fn event(self, owner: &str, id: &str, image: Option<String>) -> EventSyncRequest {
        let mode = self
            .mode
            .filter(|m| !m.trim().is_empty())
            .unwrap_or_else(|| "Casual".into());
        let draft = value(&self.status).trim().eq_ignore_ascii_case("draft");
        EventSyncRequest {
            id: Some(id.into()),
            user_id: Some(owner.into()),
            creator_user_id: Some(owner.into()),
            status: Some(if draft { "DR" } else { "A" }.into()),
            title: self.title,
            subtitle: self.subtitle,
            visibility: self.visibility,
            blind_mode: Some("Open Event".into()),
            start_at_iso: self.start_at,
            end_at_iso: self.end_at,
            image_url: image,
            source_link: self.source_link,
            location: self.location,
            capacity_min: self.capacity_min,
            capacity_max: self.capacity_max,
            capacity_total: self.capacity_max,
            frequency: Some("One-time".into()),
            event_type: Some("main".into()),
            topics: Some(self.topics.unwrap_or_default()),
            sub_events_enabled: Some(mode == "Mingle"),
            mode: Some(mode),
            mingle_configuration: self.mingle_configuration,
            ..Default::default()
        }
    }
}

async fn allocate(db: &Database, owner: &str, kind: &str, id: &str) -> Response<String> {
    let now = iso(OffsetDateTime::now_utc());
    let row=db.collection::<Document>(EXTERNAL_IDS).find_one_and_update(
doc!{"ownerUserId":owner,"resourceType":kind,"externalId":id},
doc!{"$setOnInsert":{"_id":Uuid::new_v4().to_string(),"internalId":Uuid::new_v4().to_string(),"createdAtIso":&now},"$set":{"updatedAtIso":&now}}
).upsert(true).return_document(ReturnDocument::After).await.map_err(|_|STORAGE)?.ok_or(STORAGE)?;
    Ok(text(&row, "internalId").into())
}

// A retry uses one projected read for mappings and one for owned resources.
async fn previous_imports(
    db: &Database,
    owner: &str,
    resource: Resource,
    ids: HashSet<&str>,
) -> Response<(HashMap<String, String>, HashSet<String>)> {
    let (kind, collection, field) = resource.fields();
    let mut previous = HashMap::new();
    let mut found = HashSet::new();
    if ids.is_empty() {
        return Ok((previous, found));
    }
    let mut rows=db.collection::<Document>(EXTERNAL_IDS).find(doc!{"ownerUserId":owner,"resourceType":kind,"externalId":{"$in":ids.into_iter().collect::<Vec<_>>()}}).projection(doc!{"externalId":1,"internalId":1}).await.map_err(|_|STORAGE)?;
    while let Some(row) = rows.try_next().await.map_err(|_| STORAGE)? {
        previous.insert(
            text(&row, "externalId").to_owned(),
            text(&row, "internalId").to_owned(),
        );
    }
    if !previous.is_empty() {
        let mut filter = doc! {"ownerUserId":owner};
        filter.insert(
            field,
            doc! {"$in":previous.values().cloned().collect::<Vec<_>>()},
        );
        let mut projection = Document::new();
        projection.insert(field, 1);
        let mut rows = db
            .collection::<Document>(collection)
            .find(filter)
            .projection(projection)
            .await
            .map_err(|_| STORAGE)?;
        while let Some(row) = rows.try_next().await.map_err(|_| STORAGE)? {
            found.insert(text(&row, field).to_owned());
        }
    }
    Ok((previous, found))
}

pub struct Import<'a> {
    pub client: &'a Client,
    pub store: Option<&'a S3Store>,
    pub redis: &'a redis::Client,
    pub outbox: Outbox<'a>,
    pub resource: Resource,
}

impl Import<'_> {
    async fn save(
        &self,
        item: SyncItem,
        actor: &Document,
        owner: &str,
        id: &str,
        image: Option<String>,
    ) -> Response<Option<String>> {
        let c = self.client;
        match self.resource {
            Resource::Event => Ok(sync_event(
                &c.db,
                actor,
                self.redis,
                c.demo,
                &self.outbox,
                &item.event(owner, id, image),
            )
            .await?
            .and_then(|v| v.id)),
            Resource::Asset => Ok(save_asset(
                &self.outbox,
                actor,
                AssetSave::Editor(&item.asset(owner, id, image)),
            )
            .await?
            .map(|v| v.id)),
            Resource::Campaign => {
                campaigns::create_imported(
                    &c.db,
                    actor,
                    id,
                    item.title.ok_or(BAD)?,
                    item.description.ok_or(BAD)?,
                    item.kind.ok_or(BAD)?,
                    item.category.ok_or(BAD)?,
                    image,
                )
                .await?;
                Ok(Some(id.into()))
            }
        }
    }

    pub async fn create(
        &self,
        batch: Batch,
        mut images: HashMap<String, Image>,
    ) -> Response<Value> {
        let c = self.client;
        let selected = if self.resource == Resource::Campaign {
            Some(campaigns::actor(&c.db, &c.profile).await?)
        } else {
            None
        };
        let actor = selected.as_ref().unwrap_or(&c.profile);
        let owner = if selected.is_some() {
            text(actor, "userId")
        } else {
            &c.identity.owner_user_id
        };
        if owner.is_empty() {
            return Err(StatusCode::FORBIDDEN);
        }
        if batch.items.is_empty() || batch.items.len() > MAX_BATCH || images.len() > MAX_BATCH {
            return Err(BAD);
        }
        let keys: Vec<_> = batch.items.iter().map(item_id).collect();
        let ids: HashSet<_> = keys
            .iter()
            .map(String::as_str)
            .filter(|k| valid_id(k))
            .collect();
        if images.keys().any(|id| !ids.contains(id.as_str())) {
            return Err(BAD);
        }
        let (previous, exists) = previous_imports(&c.db, owner, self.resource, ids).await?;
        let (kind, _, _) = self.resource.fields();
        let mut results = Vec::with_capacity(keys.len());
        let mut seen = HashSet::new();
        for (item, id) in batch.items.into_iter().zip(keys) {
            let reject =
                |error: &str| json!({"id":id,"externalId":null,"result":"rejected","error":error});
            let Some(item) = item else {
                results.push(reject("item_required"));
                continue;
            };
            if let Err(reason) = item.validate(self.resource, &id, &mut seen) {
                results.push(reject(reason));
                continue;
            }
            let internal = match previous.get(&id) {
                Some(internal) if exists.contains(internal) => {
                    results.push(
                        json!({"id":id,"externalId":internal,"result":"existing","error":null}),
                    );
                    continue;
                }
                Some(internal) => internal.clone(),
                None => allocate(&c.db, owner, kind, &id).await?,
            };
            if internal.is_empty() {
                return Err(STORAGE);
            }
            let image = if let Some(file) = images.remove(&id) {
                let Some(store) = self.store else {
                    results.push(reject("image_upload_failed"));
                    continue;
                };
                let storage = Storage {
                    store,
                    demo: c.demo,
                    operator: false,
                };
                let Some(saved) = storage
                    .store_image_set(
                        owner,
                        &format!("{kind}-{internal}"),
                        Upload {
                            name: &file.name,
                            content_type: &file.mime,
                            data: &file.data,
                        },
                        true,
                    )
                    .await
                    .map_err(|_| STORAGE)?
                else {
                    results.push(reject("image_upload_failed"));
                    continue;
                };
                Some(saved.image_url)
            } else {
                None
            };
            let result = match self.save(item, actor, owner, &internal, image).await {
                Ok(Some(saved)) if !saved.is_empty() => {
                    json!({"id":id,"externalId":saved,"result":"created","error":null})
                }
                Ok(_) => reject("not_allowed_or_invalid"),
                Err(StatusCode::CONFLICT) if self.resource == Resource::Campaign => {
                    c.db.collection::<Document>("campaigns")
                        .find_one(doc! {"_id":&internal,"ownerUserId":owner})
                        .projection(doc! {"_id":1})
                        .await
                        .map_err(|_| STORAGE)?
                        .ok_or(STORAGE)?;
                    json!({"id":id,"externalId":internal,"result":"existing","error":null})
                }
                Err(e) if e.is_client_error() => reject(if self.resource == Resource::Campaign {
                    "not_allowed_or_invalid"
                } else {
                    "create_failed"
                }),
                Err(e) => return Err(e),
            };
            results.push(result);
        }
        Ok(json!({"items":results}))
    }
}
