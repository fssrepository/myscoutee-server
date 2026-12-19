use super::{
    asset_document::{asset_document, input_text, persist_asset},
    asset_requests::{request_profiles, sync_asset_request_projection},
    asset_status::apply_status,
    asset_tickets::text,
    assets::asset_account,
};
use crate::domain::{
    accounts::service::user_activity_counters::refresh_asset_counters,
    affinity::service::affinity_recompute_task::asset_requests_changed,
    assets::dto::assets_dtos::AssetReplaceRequest,
};
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
};
use myscoutee_base::{
    common::distinct_ids,
    domain::{access::access_control::allows, notifications::Outbox},
};
use std::collections::{HashMap, HashSet};
const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;

// Request IDs and membership lookups are scoped by the logical asset ID alone.
pub(super) async fn check_new_asset_ids(db: &Database, ids: Vec<&str>) -> Result<(), StatusCode> {
    if !ids.is_empty()
        && db
            .collection::<Document>("assets")
            .find_one(doc! {"assetId":{"$in":ids}})
            .projection(doc! {"_id":1})
            .await
            .map_err(|_| STORAGE)?
            .is_some()
    {
        return Err(StatusCode::CONFLICT);
    }
    Ok(())
}

pub async fn replace(
    outbox: &Outbox<'_>,
    user: &Document,
    q: &AssetReplaceRequest,
) -> Result<Vec<String>, StatusCode> {
    let (db, owner, uid) = (outbox.db, asset_account(user), text(user, "userId"));
    if owner.is_empty() || uid.is_empty() || uid != input_text(&q.user_id) {
        return Err(StatusCode::FORBIDDEN);
    }
    for subject in distinct_ids([uid, owner]) {
        if !allows(db, "asset.replace", &subject, &subject, &subject, &[])
            .await
            .map_err(|_| STORAGE)?
        {
            return Err(StatusCode::FORBIDDEN);
        }
    }
    let mut rows = db
        .collection::<Document>("assets")
        .find(doc! {"ownerUserId":owner})
        .await
        .map_err(|_| STORAGE)?;
    let mut current = HashMap::new();
    while let Some(row) = rows.try_next().await.map_err(|_| STORAGE)? {
        current.insert(text(&row, "assetId").to_string(), row);
    }
    let profiles = request_profiles(db, &[owner]).await.map_err(|_| STORAGE)?;
    let empty = Document::new();
    let mut retained = HashSet::new();
    let mut patches = vec![];
    let mut new_ids = vec![];
    for card in q.assets.iter().flatten().flatten() {
        let id = input_text(&card.id);
        let before = current.get(id).unwrap_or(&empty);
        let Some(patch) =
            asset_document(db, owner, profiles.get(owner), before, card, false).await?
        else {
            continue;
        };
        if !retained.insert(id) {
            return Err(StatusCode::CONFLICT);
        }
        if before.is_empty() {
            new_ids.push(id)
        }
        patches.push((id, patch));
    }
    check_new_asset_ids(db, new_ids).await?;
    let mut trashed = vec![];
    for (id, patch) in patches {
        let before = current.get(id).unwrap_or(&empty);
        let saved = persist_asset(db, before, patch).await?;
        sync_asset_request_projection(db, before, &saved)
            .await
            .map_err(|_| STORAGE)?;
        asset_requests_changed(db, id, owner)
            .await
            .map_err(|_| STORAGE)?;
    }
    for (id, row) in &current {
        if retained.contains(id.as_str()) || text(row, "status") == "T" {
            continue;
        }
        apply_status(outbox, row.clone(), owner, false).await?;
        trashed.push(id.clone());
    }
    refresh_asset_counters(db, owner)
        .await
        .map_err(|_| STORAGE)?;
    Ok(trashed)
}
