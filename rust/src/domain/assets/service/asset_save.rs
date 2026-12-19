use super::{
    asset_document::{
        asset_document, input_text, normalized_requests, persist_asset, valid_asset_type,
    },
    asset_request_policy::{
        allow_request_changes, payment_status, preserve_request_audits, request_payments,
    },
    asset_requests::{request_profiles, sync_asset_request_projection},
    asset_scoped_members::ScopedAssetChange,
    asset_status::{changed_asset_card, score_asset_patch},
    asset_tickets::{optional, text},
    assets::asset_account,
};
use crate::domain::{
    accounts::service::user_activity_counters::refresh_asset_counters,
    affinity::service::affinity_recompute_task::asset_requests_changed,
    assets::dto::assets_dtos::{Asset, AssetRequestsSaveRequest, AssetUpsertRequest},
    content::service::content_moderation::register_asset,
};
use axum::http::StatusCode;
use mongodb::{
    Database,
    bson::{Document, doc},
};
use myscoutee_base::{
    common::iso,
    domain::{access::access_control::allows, notifications::Outbox},
};
use time::OffsetDateTime;
const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;

async fn owner_id(db: &Database, user: &Document, uid: &str) -> Result<String, StatusCode> {
    if uid == text(user, "userId") {
        return Ok(asset_account(user).to_owned());
    }
    let profile = db
        .collection::<Document>("users")
        .find_one(doc! {"userId":uid})
        .projection(doc! {"accountUserId":1})
        .await
        .map_err(|_| STORAGE)?;
    Ok(profile
        .as_ref()
        .and_then(|p| optional(text(p, "accountUserId")))
        .unwrap_or(uid)
        .to_owned())
}

pub enum AssetSave<'a> {
    Editor(&'a AssetUpsertRequest),
    Requests(&'a AssetRequestsSaveRequest),
}
pub async fn save_asset(
    outbox: &Outbox<'_>,
    user: &Document,
    request: AssetSave<'_>,
) -> Result<Option<Asset>, StatusCode> {
    let (db, actor) = (outbox.db, asset_account(user));
    let (id, uid, requests, editor) = match request {
        AssetSave::Editor(q) => {
            let Some(card) = q.asset.as_ref() else {
                return Ok(None);
            };
            if !valid_asset_type(input_text(&card.r#type)) {
                return Ok(None);
            }
            (
                input_text(&card.id),
                input_text(&q.user_id),
                &card.requests,
                Some(card),
            )
        }
        AssetSave::Requests(q) => (
            input_text(&q.asset_id),
            input_text(&q.user_id),
            &q.requests,
            None,
        ),
    };
    if actor.is_empty() || id.is_empty() || uid.is_empty() {
        return Ok(None);
    }
    let owner = owner_id(db, user, uid).await?;
    let filter = doc! {"assetId":id,"ownerUserId":&owner};
    let assets = db.collection::<Document>("assets");
    let lookup = if editor.is_some() {
        doc! {"assetId":id}
    } else {
        filter.clone()
    };
    let before = assets
        .find_one(lookup)
        .await
        .map_err(|_| STORAGE)?
        .unwrap_or_default();
    if before.is_empty() && editor.is_none() {
        return Ok(None);
    }
    let creating = before.is_empty() || text(&before, "ownerUserId") != owner;
    let key = if creating {
        "asset.create"
    } else {
        "asset.edit"
    };
    let full = allows(db, key, actor, &owner, id, &[])
        .await
        .map_err(|_| STORAGE)?
        && (creating || text(&before, "ownerReleasedAtIso").is_empty());
    if creating {
        if !full {
            return Ok(None);
        }
        if !before.is_empty() {
            return Err(StatusCode::CONFLICT);
        }
    }
    let profiles = request_profiles(db, &[&owner]).await.map_err(|_| STORAGE)?;
    let profile = profiles.get(&owner);
    let mut patch = if let Some(card) = editor.filter(|_| full) {
        let Some(patch) = asset_document(db, &owner, profile, &before, card, true).await? else {
            return Ok(None);
        };
        patch
    } else {
        let normalized = normalized_requests(requests.iter().flatten().flatten())?;
        doc! {"requests":normalized,"updatedDate":iso(OffsetDateTime::now_utc()),"updatedUser":&owner,"workspaceGroupId":profile.and_then(|p|optional(text(p,"workspaceGroupId")))}
    };
    if !before.is_empty() {
        preserve_request_audits(&before, &mut patch, full);
        if !allow_request_changes(db, user, &before, &patch, full)
            .await
            .map_err(|_| STORAGE)?
        {
            return Ok(None);
        }
        if !full || editor.is_none() {
            score_asset_patch(db, &before, &mut patch, profile)
                .await
                .map_err(|_| STORAGE)?;
        }
    }
    let payments = request_payments(db, &before, &patch, None).await?;
    let mut after = persist_asset(db, &before, patch).await?;
    if full {
        register_asset(db, &after).await?;
        if let Some(fresh) = assets.find_one(filter).await.map_err(|_| STORAGE)? {
            after = fresh;
        }
    }
    sync_asset_request_projection(db, &before, &after)
        .await
        .map_err(|_| STORAGE)?;
    let change = ScopedAssetChange { before, after };
    change.notify(db, "", "", actor, outbox).await?;
    asset_requests_changed(db, id, &owner)
        .await
        .map_err(|_| STORAGE)?;
    payments
        .apply(db, text(&change.after, "title"), outbox.demo)
        .await
        .map_err(payment_status)?;
    refresh_asset_counters(db, &owner)
        .await
        .map_err(|_| STORAGE)?;
    changed_asset_card(db, &change.after, &owner)
        .await
        .map(Some)
}
