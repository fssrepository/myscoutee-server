use super::asset_tickets::text;
use crate::domain::{
    assets::{
        dto::assets_dtos::{
            AssetAvailabilityQuery, AssetOccupancyPage, AssetOccupancyRow, AssetOccupancyStat,
        },
        mapper::asset_availability::{occupancy_page, occupancy_stats_page},
    },
    groups::service::group_directory::workspaces,
};
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
    error::Result,
};
use myscoutee_base::common::distinct_ids;
use std::collections::HashMap;

fn now() -> chrono::NaiveDateTime {
    chrono::DateTime::<chrono::Utc>::from(std::time::SystemTime::now()).naive_utc()
}
async fn owner_requests(db: &Database, owner: &str, asset: &str) -> Result<Vec<Document>> {
    if owner.is_empty() || asset.is_empty() {
        return Ok(vec![]);
    }
    db.collection("assetRequests")
        .find(doc! {"ownerUserId":owner,"assetId":asset,"status":{"$ne":"D"}})
        .await?
        .try_collect()
        .await
}

pub async fn load_occupancy(
    db: &Database,
    owner: &str,
    asset: &str,
    q: &AssetAvailabilityQuery,
) -> Result<AssetOccupancyPage<AssetOccupancyRow>> {
    let rows = owner_requests(db, owner, asset).await?;
    let mut page = occupancy_page(&rows, q, now());
    let ids = distinct_ids(page.items.iter().filter_map(|r| r.event_id.as_deref()));
    if ids.is_empty() {
        return Ok(page);
    }
    let mut events = db
        .collection::<Document>("events")
        .find(doc! {"sourceId":{"$in":ids}})
        .projection(doc! {"sourceId":1,"workspaceGroupId":1})
        .await?;
    let mut by_event = HashMap::new();
    while let Some(event) = events.try_next().await? {
        let group = text(&event, "workspaceGroupId");
        if !group.is_empty() {
            by_event.insert(text(&event, "sourceId").to_owned(), group.to_owned());
        }
    }
    if by_event.is_empty() {
        return Ok(page);
    }
    let groups = distinct_ids(by_event.values().map(String::as_str));
    let spaces = workspaces(db, Some(&groups)).await?;
    for r in &mut page.items {
        if let Some(group) = r.event_id.as_ref().and_then(|id| by_event.get(id)) {
            r.workspace_group_id = Some(group.clone());
            r.workspace_group_name = spaces
                .get(group)
                .map(|w| w.name.clone())
                .filter(|s| !s.is_empty());
        }
    }
    Ok(page)
}
pub async fn load_occupancy_stats(
    db: &Database,
    owner: &str,
    asset: &str,
    q: &AssetAvailabilityQuery,
) -> Result<AssetOccupancyPage<AssetOccupancyStat>> {
    let rows = owner_requests(db, owner, asset).await?;
    Ok(occupancy_stats_page(owner, asset, &rows, q, now()))
}
