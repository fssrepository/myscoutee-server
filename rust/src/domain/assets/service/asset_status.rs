use super::{
    asset_lifecycle_work::update_asset_snapshot,
    asset_lifecycle_work::{deliver, prepare_asset_effect},
    asset_member_notifications::{asset_title, responsible_users},
    asset_requests::{asset_requests, deleted_request, request_profiles},
    asset_tickets::{optional, text},
    assets::{AssetAudience, asset_account, asset_card},
};
use crate::domain::{
    affinity::service::absolute_affinity::asset_scores,
    assets::dto::assets_dtos::{Asset, AssetDeleteRequest},
};
use axum::http::StatusCode;
use mongodb::{
    Database,
    bson::{Document, doc},
};
use myscoutee_base::{
    common::{distinct_ids, iso},
    domain::{
        access::access_control::allows,
        notifications::{NotificationIntent, Outbox},
    },
};
use time::OffsetDateTime;
const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;

pub(super) async fn asset_owner_action(
    db: &Database,
    user: &Document,
    q: &AssetDeleteRequest,
    key: &str,
) -> Result<Option<Document>, StatusCode> {
    let (actor, uid) = (asset_account(user), text(user, "userId"));
    let id = q.asset_id.as_deref().unwrap_or_default().trim();
    if actor.is_empty()
        || uid.is_empty()
        || id.is_empty()
        || uid != q.user_id.as_deref().unwrap_or_default().trim()
    {
        return Err(StatusCode::FORBIDDEN);
    }
    for subject in distinct_ids([uid, actor]) {
        if !allows(db, key, &subject, &subject, id, &[])
            .await
            .map_err(|_| STORAGE)?
        {
            return Err(StatusCode::FORBIDDEN);
        }
    }
    let asset = db
        .collection::<Document>("assets")
        .find_one(doc! {"assetId":id,"ownerUserId":actor})
        .await
        .map_err(|_| STORAGE)?;
    Ok(asset.filter(|row| text(row, "ownerReleasedAtIso").is_empty()))
}
async fn availability_notification(
    db: &Database,
    asset: &Document,
    actor: &str,
    restore: bool,
) -> mongodb::error::Result<Option<NotificationIntent>> {
    let managers = responsible_users(db, asset).await?;
    let audience = AssetAudience::load(db, std::slice::from_ref(asset), actor).await?;
    let requesters = asset_requests(asset)
        .filter(|r| !deleted_request(r))
        .map(|r| text(r, "userId"));
    let recipients = distinct_ids(
        requesters
            .chain(
                managers
                    .iter()
                    .map(String::as_str)
                    .filter(|uid| audience.active(uid)),
            )
            .filter(|&uid| uid != actor),
    );
    if recipients.is_empty() {
        return Ok(None);
    }
    let id = text(asset, "assetId");
    let title = asset_title(asset);
    let (kind, heading, change, status, previous) = if restore {
        (
            "asset-restored",
            "Asset restored",
            " is available again.",
            "A",
            "T",
        )
    } else {
        (
            "asset-unavailable",
            "Asset unavailable",
            " is no longer available.",
            "T",
            "A",
        )
    };
    let logo = "/assets/logo/heart.webp";
    Ok(Some(NotificationIntent {
        r#type: kind.into(),
        entity_type: "asset".into(),
        entity_id: id.into(),
        recipient_scope: "asset-affected-users".into(),
        recipient_user_ids: recipients,
        title: heading.into(),
        body: format!("{title}{change}"),
        click_url: "/game".into(),
        icon_url: optional(text(asset, "imageUrl")).unwrap_or(logo).into(),
        badge_url: logo.into(),
        tag: format!("{kind}-{id}"),
        created_user: actor.into(),
        payload: [
            ("assetId", id),
            ("assetTitle", title),
            ("assetStatus", status),
            ("previousStatus", previous),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect(),
        ..Default::default()
    }))
}

pub(super) async fn score_asset_patch(
    db: &Database,
    asset: &Document,
    patch: &mut Document,
    owner: Option<&Document>,
) -> mongodb::error::Result<()> {
    let mut scored = asset.clone();
    scored.extend(patch.clone());
    let (affinity, boost) = asset_scores(db, &scored, owner).await?;
    patch.insert("affinity", affinity);
    patch.insert("boost", boost);
    Ok(())
}
pub(super) async fn changed_asset_card(
    db: &Database,
    asset: &Document,
    actor: &str,
) -> Result<Asset, StatusCode> {
    let audience = AssetAudience::load(db, std::slice::from_ref(asset), actor)
        .await
        .map_err(|_| STORAGE)?;
    let detail = audience
        .detail(
            asset,
            actor,
            (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1000000) as i64,
        )
        .map_err(|_| STORAGE)?;
    Ok(asset_card(detail))
}

pub async fn change_status(
    outbox: &Outbox<'_>,
    user: &Document,
    q: &AssetDeleteRequest,
    restore: bool,
) -> Result<(Option<Asset>, bool), StatusCode> {
    let db = outbox.db;
    let actor = asset_account(user);
    let key = if restore {
        "asset.restore"
    } else {
        "asset.delete"
    };
    let Some(asset) = asset_owner_action(db, user, q, key).await? else {
        return Ok((None, false));
    };
    if restore != (text(&asset, "status") == "T") {
        return Ok((None, false));
    }
    apply_status(outbox, asset, actor, restore).await
}

pub(super) async fn apply_status(
    outbox: &Outbox<'_>,
    asset: Document,
    actor: &str,
    restore: bool,
) -> Result<(Option<Asset>, bool), StatusCode> {
    let db = outbox.db;
    let now = iso(OffsetDateTime::now_utc());
    let mut patch = doc! {"updatedDate":&now,"updatedUser":actor};
    let mut unset = vec!["statusBeforeSuppression"];
    if restore {
        patch.insert("status", "A");
        unset.push("trashedAtIso");
        let profiles = request_profiles(db, &[actor]).await.map_err(|_| STORAGE)?;
        score_asset_patch(db, &asset, &mut patch, profiles.get(actor))
            .await
            .map_err(|_| STORAGE)?;
    } else {
        patch.insert("status", "T");
        patch.insert("trashedAtIso", now);
    }
    let notice = availability_notification(db, &asset, actor, restore)
        .await
        .map_err(|_| STORAGE)?;
    prepare_asset_effect(
        &asset,
        &mut patch,
        actor,
        (!restore).then_some("trashed"),
        notice,
        &[actor],
    )
    .map_err(|_| STORAGE)?;
    let next = update_asset_snapshot(db, &asset, patch, &unset)
        .await
        .map_err(|_| STORAGE)?
        .ok_or(StatusCode::CONFLICT)?;
    deliver(db, &next, outbox).await.map_err(|_| STORAGE)?;
    if !restore {
        return Ok((None, true));
    }
    Ok((Some(changed_asset_card(db, &next, actor).await?), true))
}
