use super::chat_record_context::{OwnerParts, owner_parts};
use crate::domain::{
    assets::service::asset_ownership::find_by_owners_and_ids,
    events::{
        mapper::sub_event_item_mapper::sub_event_item,
        service::{
            event_ownership::chat_navigation_events,
            event_resource_directory::{resources_for_owners, stages_for_owners},
            member_directory::members_by_owners,
        },
    },
};
use futures_util::future::BoxFuture;
use mongodb::{
    Database,
    bson::{Bson, Document},
    error::Result,
};
use myscoutee_base::{
    common::distinct_ids,
    domain::{
        accounts::{count, profile_strings},
        chat::{
            Chat,
            mapper::chat::{nullable, text},
            service::chat::PageDetails,
        },
    },
};
use serde_json::{Value, json};
use std::collections::HashMap;

#[derive(Default)]
struct ActivityData {
    members: HashMap<(&'static str, String), Vec<Document>>,
    resources: HashMap<(String, String, String), Vec<Document>>,
    assets: HashMap<(String, String), Document>,
    stages: HashMap<(String, String), Document>,
    events: HashMap<(String, String), Document>,
}

fn documents<'a>(row: &'a Document, key: &str) -> impl Iterator<Item = &'a Document> {
    row.get_array(key)
        .into_iter()
        .flatten()
        .filter_map(Bson::as_document)
}

fn unique(ids: &[String]) -> Vec<String> {
    distinct_ids(ids.iter().map(String::as_str))
}

// Resolve membership for one page before the base mapper loads its profile summaries.
pub fn present<'a>(
    db: &'a Database,
    records: &'a mut [Chat],
) -> BoxFuture<'a, Result<HashMap<String, PageDetails>>> {
    Box::pin(async move {
        let parts: Vec<_> = records.iter().map(owner_parts).collect();
        let mut owners: HashMap<_, Vec<String>> = HashMap::new();
        let mut event_ids = vec![];
        let mut viewers = vec![];
        let mut resources = vec![];
        for (chat, key) in records.iter().zip(&parts) {
            if key.kind.is_empty() || chat.owner_id.is_empty() {
                continue;
            }
            owners
                .entry(key.kind)
                .or_default()
                .push(chat.owner_id.clone());
            if key.kind != "event" {
                event_ids.push(key.event.clone());
                if !key.sub.is_empty() {
                    resources.extend([key.event.clone(), chat.owner_id.clone()]);
                    viewers.push(chat.owner_user_id.clone());
                }
            }
        }
        if owners.is_empty() {
            return Ok(HashMap::new());
        }
        let data = ActivityData::load(
            db,
            owners,
            unique(&event_ids),
            unique(&viewers),
            unique(&resources),
        )
        .await?;
        let mut result = HashMap::new();
        for (chat, key) in records.iter_mut().zip(&parts) {
            if key.kind.is_empty() || chat.owner_id.is_empty() {
                continue;
            }
            let (mut accepted, mut pending) = (0, 0);
            let mut ids = Vec::new();
            for row in data
                .members
                .get(&(key.kind, chat.owner_id.clone()))
                .into_iter()
                .flatten()
            {
                match text(row, "status").to_ascii_lowercase().as_str() {
                    "accepted" => {
                        accepted += 1;
                        ids.push(text(row, "userId"));
                    }
                    "pending" => pending += 1,
                    _ => {}
                }
            }
            chat.member_ids = distinct_ids(ids);
            result.insert(
                chat.chat_id.clone(),
                PageDetails {
                    metrics: data.metrics(chat, key, accepted, pending),
                    navigation_context: data.navigation(chat, key, accepted, pending)?,
                },
            );
        }
        Ok(result)
    })
}

impl ActivityData {
    async fn load(
        db: &Database,
        owners: HashMap<&'static str, Vec<String>>,
        event_ids: Vec<String>,
        viewers: Vec<String>,
        resource_ids: Vec<String>,
    ) -> Result<Self> {
        let mut data = Self::default();
        for (kind, ids) in owners {
            for row in members_by_owners(db, kind, &unique(&ids)).await? {
                data.members
                    .entry((kind, text(&row, "ownerId").into()))
                    .or_default()
                    .push(row);
            }
        }
        let mut assets = vec![];
        for row in resources_for_owners(db, &viewers, &resource_ids).await? {
            if let Ok(assignments) = row.get_document("assetAssignmentIds") {
                for key in assignments.keys() {
                    assets.extend(profile_strings(assignments, key));
                }
            }
            data.resources
                .entry((
                    text(&row, "assetOwnerUserId").into(),
                    text(&row, "ownerId").into(),
                    text(&row, "subEventId").into(),
                ))
                .or_default()
                .push(row);
        }
        for row in find_by_owners_and_ids(db, &viewers, &unique(&assets)).await? {
            data.assets.insert(
                (
                    text(&row, "ownerUserId").into(),
                    text(&row, "assetId").into(),
                ),
                row,
            );
        }
        for row in stages_for_owners(db, &resource_ids).await? {
            data.stages.insert(
                (
                    text(&row, "ownerId").into(),
                    text(&row, "subEventId").into(),
                ),
                row,
            );
        }
        for row in chat_navigation_events(db, &event_ids).await? {
            let id = text(&row, "sourceId").to_owned();
            data.events
                .entry((String::new(), id.clone()))
                .or_insert_with(|| row.clone());
            if let Some(owner) = nullable(text(&row, "ownerUserId")) {
                data.events.insert((owner.into(), id), row);
            }
        }
        Ok(data)
    }

    fn metrics(&self, chat: &Chat, key: &OwnerParts, accepted: i64, mut pending: i64) -> Value {
        let mut value = json!({"members":bucket(accepted,pending,0,0),"transport":null,"accommodation":null,"supplies":null,"groupsCount":null,"pendingTotal":pending});
        if key.sub.is_empty() {
            return value;
        }
        let mut owners = vec![];
        if key.kind != "group" && !key.event.is_empty() {
            owners.push(&key.event)
        }
        owners.push(&chat.owner_id);
        let mut selected = HashMap::new();
        for owner in owners {
            for row in self
                .resources
                .get(&(chat.owner_user_id.clone(), owner.clone(), key.sub.clone()))
                .into_iter()
                .flatten()
            {
                let id = nullable(text(row, "recordId"))
                    .or_else(|| nullable(text(row, "_id")))
                    .map(str::to_owned)
                    .or_else(|| row.get_object_id("_id").ok().map(|v| v.to_hex()))
                    .unwrap_or_else(|| owner.clone());
                selected.insert(id, row);
            }
        }
        for kind in ["Transport", "Accommodation", "Supplies"] {
            let totals = self.asset_bucket(&selected, kind);
            pending += totals["pending"].as_i64().unwrap_or_default();
            value[kind.to_ascii_lowercase()] = totals;
        }
        for owner in [&key.event, &chat.owner_id] {
            if let Some(stage) = self.stages.get(&(owner.clone(), key.sub.clone())) {
                value["groupsCount"] = count(stage, "groupsCount").into();
                break;
            }
        }
        value["pendingTotal"] = pending.into();
        value
    }

    fn asset_bucket(&self, resources: &HashMap<String, &Document>, kind: &str) -> Value {
        let (mut accepted, mut pending, mut minimum, mut maximum) = (0, 0, 0, 0);
        for &row in resources.values() {
            let settings = row
                .get_document("assetSettingsByType")
                .and_then(|d| d.get_document(kind))
                .ok();
            let mut ids = row
                .get_document("assetAssignmentIds")
                .map(|d| profile_strings(d, kind))
                .unwrap_or_default();
            if ids.is_empty()
                && let Some(map) = settings
            {
                ids.extend(map.keys().cloned())
            }
            for id in ids {
                let setting = settings.and_then(|m| m.get_document(&id).ok());
                minimum += setting.map_or(0, |v| count(v, "capacityMin"));
                let asset = self
                    .assets
                    .get(&(text(row, "assetOwnerUserId").into(), id.clone()));
                maximum += setting
                    .filter(|m| m.get("capacityMax").is_some_and(|v| v != &Bson::Null))
                    .map_or_else(
                        || asset.map_or(0, |a| count(a, "capacityTotal")),
                        |v| count(v, "capacityMax"),
                    );
                if kind == "Supplies" {
                    if let Ok(supply) = row.get_document("supplyContributionEntriesByAssetId") {
                        accepted += documents(supply, &id)
                            .map(|d| count(d, "quantity"))
                            .sum::<i64>();
                    }
                } else if let Some(asset) = asset {
                    let (a, p) =
                        asset_request_counts(asset, text(row, "ownerId"), text(row, "subEventId"));
                    accepted += a;
                    pending += p;
                }
            }
        }
        bucket(accepted, pending, minimum, maximum)
    }

    fn navigation(
        &self,
        chat: &Chat,
        key: &OwnerParts,
        accepted: i64,
        pending: i64,
    ) -> Result<Value> {
        if key.event.is_empty() || key.kind == "event" {
            return Ok(Value::Null);
        }
        let Some(event) = self
            .events
            .get(&(chat.owner_user_id.clone(), key.event.clone()))
            .or_else(|| self.events.get(&(String::new(), key.event.clone())))
        else {
            return Ok(Value::Null);
        };
        let target = if text(event, "creatorUserId") == chat.owner_user_id
            || profile_strings(event, "admins").contains(&chat.owner_user_id)
        {
            "hosting"
        } else {
            "events"
        };
        let Some(row) = documents(event, "subEvents").find(|v| text(v, "id") == key.sub) else {
            return Ok(Value::Null);
        };
        let item = sub_event_item(row)?;
        let group = if key.kind == "group" {
            documents(row,"groups").find(|d|text(d,"id")==key.group).map(|entry|json!({
    "id":key.group,"name":text(entry,"name"),"source":text(entry,"source"),"accepted":accepted,"pending":pending,
    "capacityMin":count(entry,"capacityMin"),"capacityMax":count(entry,"capacityMax")
   }))
        } else {
            None
        };
        Ok(
            json!({"eventId":key.event,"eventTitle":text(event,"title"),"eventTarget":target,"eventPendingMembers":count(event,"pendingMembers"),"subEvent":item,"group":group}),
        )
    }
}

fn bucket(accepted: i64, pending: i64, minimum: i64, maximum: i64) -> Value {
    json!({"accepted":accepted,"pending":pending,"capacityMin":minimum,"capacityMax":minimum.max(maximum).max(accepted+pending)})
}

fn asset_request_counts(asset: &Document, owner: &str, sub: &str) -> (i64, i64) {
    let mut states = HashMap::new();
    for req in documents(asset, "requests") {
        let Ok(booking) = req.get_document("booking") else {
            continue;
        };
        if text(booking, "eventId") != owner || text(booking, "subEventId") != sub {
            continue;
        }
        let status = text(req, "status").to_ascii_lowercase();
        let Some(id) = ["id", "_id", "userId"]
            .iter()
            .find_map(|k| nullable(text(req, k)))
        else {
            continue;
        };
        if matches!(status.as_str(), "accepted" | "pending") {
            *states.entry(id).or_insert(false) |= status == "accepted";
        }
    }
    let accepted = states.values().filter(|v| **v).count() as i64;
    (accepted, states.len() as i64 - accepted)
}
