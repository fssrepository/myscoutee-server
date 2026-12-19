use futures_util::future::BoxFuture;
use mongodb::{
    Database,
    bson::{Document, doc},
    error::Result,
};
use myscoutee_base::domain::integrations::service::mcp_event_catalog::{
    ASSET_CHANGED, EVENT_CHANGED, EVENT_ENCOUNTERS,
};

pub fn owns<'a>(
    db: &'a Database,
    owner: &'a str,
    name: &'a str,
    resource: &'a str,
) -> BoxFuture<'a, Result<bool>> {
    Box::pin(async move {
        let (collection, filter) = match name {
            ASSET_CHANGED => ("assets", doc! {"ownerUserId":owner,"assetId":resource}),
            EVENT_CHANGED | EVENT_ENCOUNTERS => ("events", owned_event(owner, resource)),
            _ => return Ok(false),
        };
        Ok(db
            .collection::<Document>(collection)
            .find_one(filter)
            .projection(doc! {"_id":1})
            .await?
            .is_some())
    })
}

use axum::http::StatusCode;
use futures_util::TryStreamExt;
use myscoutee_base::{common::name_uuid, domain::chat::mapper::chat::text};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

type Response = std::result::Result<Value, StatusCode>;
const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;

pub(super) fn owned_event(owner: &str, id: &str) -> Document {
    doc! {"ownerUserId":owner,"sourceId":id,"$or":[{"creatorUserId":owner},{"admins":owner}]}
}

pub async fn event(db: &Database, owner: &str, id: &str) -> Response {
    let row = db
        .collection::<Document>("events")
        .find_one(owned_event(owner, id))
        .projection(doc! {"title":1,"status":1,"sourceLink":1,"mode":1,"mingleConfiguration":1})
        .await
        .map_err(|_| STORAGE)?
        .ok_or(StatusCode::NOT_FOUND)?;
    mapped_resource(db, owner, "event", id, &row)
        .await
        .map_err(|_| STORAGE)
}

pub(super) async fn mapped_resource(
    db: &Database,
    owner: &str,
    kind: &str,
    id: &str,
    row: &Document,
) -> Result<Value> {
    let mapping = db
        .collection::<Document>("integrationExternalIds")
        .find_one(doc! {"ownerUserId":owner,"resourceType":kind,"internalId":id})
        .projection(doc! {"externalId":1})
        .await?;
    let mapped = mapping.as_ref().and_then(|d| d.get_str("externalId").ok());
    if kind != "event" {
        return Ok(
            json!({"id":mapped,"externalId":id,"title":row.get_str("title").ok(),"status":row.get_str("status").ok()}),
        );
    }
    let status = match text(row, "status") {
        s @ ("A" | "DR" | "T" | "UR" | "B" | "D" | "I") => s,
        _ => "A",
    };
    let mode = match text(row, "mode").to_ascii_lowercase().as_str() {
        "tournament" => "Tournament",
        "mingle" => "Mingle",
        _ => "Casual",
    };
    let config = row
        .get_document("mingleConfiguration")
        .ok()
        .map(|settings| {
            let mut result = json!({});
            for field in [
                "groupSize",
                "plannedRounds",
                "roundDurationMinutes",
                "breakDurationMinutes",
                "requireGenderBalance",
            ] {
                result[field] = json!(settings.get(field));
            }
            result
        });
    Ok(
        json!({"id":mapped,"externalId":id,"title":row.get_str("title").ok(),"status":status,"sourceLink":row.get_str("sourceLink").ok(),"mode":mode,"mingleConfiguration":config}),
    )
}

#[derive(Deserialize)]
struct Round {
    tables: Option<Vec<Table>>,
}
#[derive(Deserialize)]
struct Table {
    #[serde(rename = "memberUserIds")]
    members: Option<Vec<Option<String>>>,
}

fn encounter_pairs(rounds: Vec<Round>) -> BTreeSet<(String, String)> {
    let mut unique = BTreeSet::new();
    for round in rounds {
        for table in round.tables.unwrap_or_default() {
            let mut ids: Vec<_> = table
                .members
                .unwrap_or_default()
                .into_iter()
                .flatten()
                .filter(|s| !s.trim().is_empty())
                .collect();
            ids.sort();
            ids.dedup();
            for (index, first) in ids.iter().enumerate() {
                for second in &ids[index + 1..] {
                    unique.insert((first.clone(), second.clone()));
                }
            }
        }
    }
    unique
}

pub async fn encounters(db: &Database, owner: &str, id: &str, offset: i32, limit: i32) -> Response {
    if offset < 0 || !(1..=1000).contains(&limit) {
        return Err(StatusCode::BAD_REQUEST);
    }
    completed_encounters(db, owner, id, offset, limit).await
}

pub(super) async fn completed_encounters(
    db: &Database,
    owner: &str,
    id: &str,
    offset: i32,
    limit: i32,
) -> Response {
    let info = event(db, owner, id).await?;
    if info["mode"] != "Mingle" {
        return Err(StatusCode::CONFLICT);
    }
    let filter = doc! {"eventId":id,"status":"COMPLETED"};
    let session = db
        .collection::<Document>("activityMingleSessions")
        .find_one(filter.clone())
        .projection(doc! {"revision":1})
        .await
        .map_err(|_| STORAGE)?
        .ok_or(StatusCode::CONFLICT)?;
    let revision = session.get_i32("revision").unwrap_or_default();
    let rounds = db
        .collection::<Round>("activityMingleRounds")
        .find(filter)
        .projection(doc! {"tables.memberUserIds":1})
        .await
        .map_err(|_| STORAGE)?
        .try_collect()
        .await
        .map_err(|_| STORAGE)?;
    let all = encounter_pairs(rounds);
    let total = all.len();
    let start = total.min(offset as usize);
    let end = total.min(start + limit as usize);
    let page: Vec<_> = all.into_iter().skip(start).take(end - start).collect();
    let users: BTreeSet<_> = page
        .iter()
        .flat_map(|(a, b)| [a.clone(), b.clone()])
        .collect();
    let mut mappings = BTreeMap::new();
    if !users.is_empty() {
        let mut rows=db.collection::<Document>("integrationExternalIds").find(doc!{"ownerUserId":owner,"resourceType":"participant","internalId":{"$in":users.iter().cloned().collect::<Vec<_>>()}}).projection(doc!{"internalId":1,"externalId":1}).await.map_err(|_|STORAGE)?;
        while let Some(row) = rows.try_next().await.map_err(|_| STORAGE)? {
            if let (Ok(key), Ok(mapped)) = (row.get_str("internalId"), row.get_str("externalId")) {
                mappings.insert(key.to_owned(), mapped.to_owned());
            }
        }
    }
    let participants:BTreeMap<_,_>=users.into_iter().map(|user|{
  let data=json!({"id":mappings.get(&user),"externalId":name_uuid(&format!("participant:{owner}:{user}"))});
  (user,data)
 }).collect();
    let pairs: Vec<_> = page
        .iter()
        .map(|(a, b)| json!({"first":&participants[a],"second":&participants[b]}))
        .collect();
    Ok(
        json!({"id":info["id"],"externalId":id,"revision":revision,"pairs":pairs,"total":total,"nextOffset":(end<total).then_some(end)}),
    )
}
