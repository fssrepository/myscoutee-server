use super::{
    asset_lifecycle_work::{deliver, prepare_asset_effect, update_asset_snapshot},
    asset_member_notifications::asset_title,
    asset_requests::{asset_requests, request_profiles, sync_asset_request_projection},
    asset_status::{asset_owner_action, changed_asset_card, score_asset_patch},
    asset_tickets::{optional, text},
    assets::{asset_account, asset_user_active, suppressed_asset},
};
use crate::domain::{
    assets::dto::assets_dtos::{Asset, AssetDeleteRequest},
    events::service::{
        activities_resources::remove_asset_from_resource_assignments,
        asset_membership::delete_asset_member,
    },
};
use axum::http::StatusCode;
use futures_util::TryStreamExt;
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
use std::collections::{BTreeMap, HashMap};
use time::OffsetDateTime;
const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;

struct Successors {
    ids: Vec<String>,
    managers: bool,
    profiles: HashMap<String, Document>,
    owner_member: Option<Document>,
}

impl Successors {
    async fn load(db: &Database, asset: &Document) -> mongodb::error::Result<Self> {
        let owner = text(asset, "ownerUserId");
        let rows: Vec<Document> = db
            .collection("activityMembers")
            .find(doc! {"ownerType":"asset","ownerId":text(asset,"assetId")})
            .await?
            .try_collect()
            .await?;
        let mut managers = vec![];
        let mut accepted: Vec<_> = asset_requests(asset)
            .filter(|r| text(r, "status") == "accepted")
            .map(|r| text(r, "userId"))
            .collect();
        let mut owner_member = None;
        for member in &rows {
            let uid = text(member, "userId");
            if uid == owner {
                owner_member = Some(member.clone());
                continue;
            }
            if !matches!(text(member, "status"), "accepted" | "A") {
                continue;
            }
            accepted.push(uid);
            if matches!(text(member, "role"), "Manager" | "Admin") {
                managers.push(uid)
            }
        }
        accepted.push(owner);
        let profiles = request_profiles(db, &accepted).await?;
        let active = |ids: Vec<&str>| {
            let mut result = distinct_ids(ids);
            result.retain(|uid| uid != owner && profiles.get(uid).is_some_and(asset_user_active));
            result
        };
        let mut ids = active(managers);
        let managers = !ids.is_empty();
        if !managers {
            ids = active(accepted)
        }
        Ok(Self {
            ids,
            managers,
            profiles,
            owner_member,
        })
    }

    fn notice(
        &self,
        asset: &Document,
        actor: &str,
        now: &str,
        take: bool,
    ) -> Option<NotificationIntent> {
        let recipients: Vec<String> = self
            .ids
            .iter()
            .filter(|s| s.as_str() != actor)
            .cloned()
            .collect();
        if recipients.is_empty() {
            return None;
        }
        let title = asset_title(asset);
        let id = text(asset, "assetId");
        let name = self
            .profiles
            .get(actor)
            .and_then(|row| optional(text(row, "name")));
        let mut payload: BTreeMap<String, String> = [
            ("assetId", id),
            ("assetTitle", title),
            ("previousOwnerUserId", text(asset, "ownerUserId")),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
        let (kind, scope, subject, body, tag) = if take {
            payload.insert("ownerUserId".into(), actor.into());
            payload.insert("actorUserId".into(), actor.into());
            (
                "asset-takeover",
                "asset-members",
                "Asset responsibility changed",
                format!(
                    "{} took over responsibility for {title}.",
                    name.unwrap_or("A member")
                ),
                format!("asset-takeover-{id}"),
            )
        } else {
            payload.insert("assetStatus".into(), "UR".into());
            let (scope, role) = if self.managers {
                ("asset-active-managers", "An Asset Manager")
            } else {
                ("asset-members", "An accepted Asset Member")
            };
            (
                "asset-owner-left",
                scope,
                "Asset needs a new owner",
                format!(
                    "{} left {title}. {role} can take over responsibility.",
                    name.unwrap_or("The Asset owner")
                ),
                format!("asset-owner-left-{id}-{now}"),
            )
        };
        let logo = "/assets/logo/heart.webp";
        Some(NotificationIntent {
            r#type: kind.into(),
            entity_type: "asset".into(),
            entity_id: id.into(),
            recipient_scope: scope.into(),
            recipient_user_ids: recipients,
            title: subject.into(),
            body,
            click_url: "/game".into(),
            icon_url: optional(text(asset, "imageUrl")).unwrap_or(logo).into(),
            badge_url: logo.into(),
            tag,
            payload,
            created_user: actor.into(),
            ..Default::default()
        })
    }
}

pub async fn leave_ownership(
    outbox: &Outbox<'_>,
    user: &Document,
    q: &AssetDeleteRequest,
) -> Result<Option<Asset>, StatusCode> {
    let db = outbox.db;
    let actor = asset_account(user);
    let Some(asset) = asset_owner_action(db, user, q, "asset.delete").await? else {
        return Ok(None);
    };
    if suppressed_asset(&asset) {
        return Ok(None);
    }
    let id = text(&asset, "assetId");
    let s = Successors::load(db, &asset).await.map_err(|_| STORAGE)?;
    let requests: Vec<_> = asset_requests(&asset)
        .filter(|r| text(r, "userId") != actor)
        .cloned()
        .collect();
    let now = iso(OffsetDateTime::now_utc());
    let mut patch = doc! {"statusBeforeSuppression":text(&asset,"status"),"status":"UR","ownerReleasedAtIso":&now,"updatedDate":&now,"updatedUser":actor,"requests":requests};
    let users: Vec<_> = s
        .ids
        .iter()
        .map(String::as_str)
        .chain(std::iter::once(actor))
        .collect();
    prepare_asset_effect(
        &asset,
        &mut patch,
        actor,
        Some("owner-left"),
        s.notice(&asset, actor, &now, false),
        &users,
    )
    .map_err(|_| STORAGE)?;
    let Some(next) = update_asset_snapshot(db, &asset, patch, &[])
        .await
        .map_err(|_| STORAGE)?
    else {
        return Ok(None);
    };
    if let Some(member) = s.owner_member {
        delete_asset_member(db, &member)
            .await
            .map_err(|_| STORAGE)?;
    }
    sync_asset_request_projection(db, &asset, &next)
        .await
        .map_err(|_| STORAGE)?;
    if s.ids.is_empty() {
        remove_asset_from_resource_assignments(db, id, actor, &now)
            .await
            .map_err(|_| STORAGE)?;
    }
    deliver(db, &next, outbox).await.map_err(|_| STORAGE)?;
    changed_asset_card(db, &next, actor).await.map(Some)
}

pub async fn take_over(
    outbox: &Outbox<'_>,
    user: &Document,
    q: &AssetDeleteRequest,
) -> Result<Option<Asset>, StatusCode> {
    let db = outbox.db;
    let actor = asset_account(user);
    let uid = text(user, "userId");
    let id = q.asset_id.as_deref().unwrap_or_default().trim();
    if actor.is_empty()
        || uid.is_empty()
        || id.is_empty()
        || uid != q.user_id.as_deref().unwrap_or_default().trim()
    {
        return Err(StatusCode::FORBIDDEN);
    }
    let asset = db
        .collection::<Document>("assets")
        .find_one(doc! {"assetId":id})
        .await
        .map_err(|_| STORAGE)?
        .ok_or(StatusCode::FORBIDDEN)?;
    if text(&asset, "status") != "UR" || text(&asset, "ownerReleasedAtIso").is_empty() {
        return Err(StatusCode::FORBIDDEN);
    }
    let owner = text(&asset, "ownerUserId");
    let s = Successors::load(db, &asset).await.map_err(|_| STORAGE)?;
    for candidate in distinct_ids([uid, actor]) {
        if !s.ids.contains(&candidate)
            || !allows(
                db,
                "asset.takeover",
                &candidate,
                &candidate,
                id,
                &[("actorCanTakeOverAsset", true)],
            )
            .await
            .map_err(|_| STORAGE)?
        {
            return Err(StatusCode::FORBIDDEN);
        }
    }
    let mut restored = text(&asset, "statusBeforeSuppression");
    if restored.is_empty() || suppressed_asset(&doc! {"status":restored}) {
        restored = "A"
    }
    let now = iso(OffsetDateTime::now_utc());
    let mut patch =
        doc! {"status":restored,"ownerUserId":actor,"updatedDate":&now,"updatedUser":actor};
    score_asset_patch(db, &asset, &mut patch, s.profiles.get(actor))
        .await
        .map_err(|_| STORAGE)?;
    prepare_asset_effect(
        &asset,
        &mut patch,
        actor,
        None,
        s.notice(&asset, actor, &now, true),
        &[owner, actor],
    )
    .map_err(|_| STORAGE)?;
    let Some(next) = update_asset_snapshot(
        db,
        &asset,
        patch,
        &["ownerReleasedAtIso", "statusBeforeSuppression"],
    )
    .await
    .map_err(|_| STORAGE)?
    else {
        return Ok(None);
    };
    db.collection::<Document>("assetRequests")
        .update_many(
            doc! {"assetId":id,"ownerUserId":owner},
            doc! {"$set":{"ownerUserId":actor}},
        )
        .await
        .map_err(|_| STORAGE)?;
    deliver(db, &next, outbox).await.map_err(|_| STORAGE)?;
    changed_asset_card(db, &next, actor).await.map(Some)
}
