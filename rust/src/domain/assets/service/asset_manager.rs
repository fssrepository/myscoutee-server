use super::{
    asset_lifecycle_work::update_asset_snapshot,
    asset_member_notifications::notify_asset_manager,
    asset_requests::{
        asset_requests, deleted_request, member_request, request_profiles,
        sync_asset_request_projection,
    },
    asset_status::score_asset_patch,
    asset_tickets::text,
    assets::{AssetAudience, asset_account, asset_card, asset_user_active},
};
use crate::domain::{
    affinity::service::affinity_recompute_task::asset_requests_changed,
    assets::dto::assets_dtos::{Asset, AssetMakeManagerRequest},
    events::service::asset_membership::{delete_asset_member, promote_asset_member},
};
use axum::http::StatusCode;
use mongodb::{
    Database,
    bson::{Document, doc},
};
use myscoutee_base::{
    common::iso,
    domain::{access::access_control::allows, notifications::NotificationDelivery},
};
use time::OffsetDateTime;

async fn manager_allowed(
    db: &Database,
    user: &Document,
    asset: &Document,
) -> mongodb::error::Result<bool> {
    let key = "asset.manager.promote.actor";
    let (uid, actor, id) = (
        text(user, "userId"),
        asset_account(user),
        text(asset, "assetId"),
    );
    let audience = AssetAudience::load(db, std::slice::from_ref(asset), actor).await?;
    if !audience.can_manage(asset, actor) {
        return Ok(false);
    }
    // The endpoint checks the signed-in profile. The asset service checks its account.
    if uid != actor {
        let allowed = asset_user_active(user)
            && (text(asset, "ownerUserId") == actor || audience.manager(id, uid));
        if !allows(db, key, uid, uid, id, &[("actorCanManageAsset", allowed)]).await? {
            return Ok(false);
        }
    }
    allows(db, key, actor, actor, id, &[("actorCanManageAsset", true)]).await
}

fn manager_requests(
    asset: &Document,
    member: &Document,
    profile: Option<&Document>,
    now: &str,
    revoke: bool,
) -> Vec<Document> {
    let target = text(member, "userId");
    let promote = |r: Option<&Document>| {
        let mut req = member_request(member, r, profile, now);
        req.insert("note", "Promoted to asset manager.");
        req
    };
    let mut requests = vec![];
    let mut matched = false;
    for req in asset_requests(asset) {
        let next = if text(req, "userId") != target {
            req.clone()
        } else if revoke {
            let mut v = req.clone();
            v.insert("note", "Borrow request approved by the owner.");
            v
        } else if !deleted_request(req) {
            matched = true;
            promote(Some(req))
        } else {
            req.clone()
        };
        requests.push(next);
    }
    if !revoke && !matched {
        requests.push(promote(None))
    }
    requests
}

pub async fn change_asset_manager(
    db: &Database,
    user: &Document,
    q: AssetMakeManagerRequest,
    revoke: bool,
    outbox: &impl NotificationDelivery,
) -> Result<Option<Asset>, StatusCode> {
    let storage = |_| StatusCode::SERVICE_UNAVAILABLE;
    let actor = asset_account(user);
    let id = q.asset_id.as_deref().unwrap_or_default().trim();
    let target = q.target_user_id.as_deref().unwrap_or_default().trim();
    if actor.is_empty()
        || id.is_empty()
        || q.user_id.as_deref().unwrap_or_default().trim() != text(user, "userId")
    {
        return Err(StatusCode::FORBIDDEN);
    }
    let asset = db
        .collection::<Document>("assets")
        .find_one(doc! {"assetId":id})
        .await
        .map_err(storage)?
        .ok_or(StatusCode::FORBIDDEN)?;
    if !manager_allowed(db, user, &asset).await.map_err(storage)? {
        return Err(StatusCode::FORBIDDEN);
    }
    let owner = text(&asset, "ownerUserId");
    if target.is_empty() || target == actor || (!revoke && target == owner) {
        return Ok(None);
    }
    let existing = db
        .collection::<Document>("activityMembers")
        .find_one(doc! {"ownerType":"asset","ownerId":id,"userId":target})
        .await
        .map_err(storage)?;
    let accepted_manager = existing.as_ref().is_some_and(|m| {
        text(m, "status") == "accepted" && matches!(text(m, "role"), "Manager" | "Admin")
    });
    if revoke != accepted_manager {
        return Ok(None);
    }
    if revoke
        && actor != owner
        && !existing
            .as_ref()
            .is_some_and(|m| text(m, "managerGrantedByUserId") == actor)
    {
        return Ok(None);
    }
    let profiles = request_profiles(db, &[target, owner])
        .await
        .map_err(storage)?;
    let profile = profiles.get(target);
    let now = iso(OffsetDateTime::now_utc());
    if !revoke {
        let known = existing
            .as_ref()
            .is_some_and(|m| text(m, "status") != "deleted")
            || asset_requests(&asset).any(|r| !deleted_request(r) && text(r, "userId") == target);
        if !known || !profile.is_some_and(asset_user_active) {
            return Ok(None);
        }
    }
    let member = doc! {"userId":target,"status":"accepted","actionAtIso":&now};
    let mut patch = doc! {"updatedDate":&now,"updatedUser":actor,"requests":manager_requests(&asset,&member,profile,&now,revoke)};
    if !revoke {
        score_asset_patch(db, &asset, &mut patch, profiles.get(owner))
            .await
            .map_err(storage)?;
    }
    let keys: Vec<_> = patch.keys().cloned().collect();
    let Some(next) = update_asset_snapshot(db, &asset, patch, &[])
        .await
        .map_err(storage)?
    else {
        return Ok(None);
    };
    let changed = if revoke {
        delete_asset_member(db, existing.as_ref().ok_or(StatusCode::CONFLICT)?)
            .await
            .map_err(storage)?
    } else {
        promote_asset_member(db, existing.as_ref(), id, target, actor, &now)
            .await
            .map_err(storage)?
            .is_some()
    };
    if !changed {
        // A conditional write rejected the role change. Undo only this asset version.
        let mut restore = Document::new();
        let mut unset = Vec::new();
        for key in &keys {
            if let Some(value) = asset.get(key) {
                restore.insert(key.as_str(), value.clone());
            } else {
                unset.push(key.as_str());
            }
        }
        update_asset_snapshot(db, &next, restore, &unset)
            .await
            .map_err(storage)?;

        return Err(StatusCode::CONFLICT);
    }
    sync_asset_request_projection(db, &asset, &next)
        .await
        .map_err(storage)?;
    asset_requests_changed(db, id, actor)
        .await
        .map_err(storage)?;
    let audience = AssetAudience::load(db, std::slice::from_ref(&next), actor)
        .await
        .map_err(storage)?;
    let name = profile.map(|p| text(p, "name")).unwrap_or_default();
    notify_asset_manager(db, &next, actor, target, name, revoke, &audience, outbox).await?;
    let detail = audience
        .detail(
            &next,
            actor,
            (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1000000) as i64,
        )
        .map_err(storage)?;
    Ok(Some(asset_card(detail)))
}
