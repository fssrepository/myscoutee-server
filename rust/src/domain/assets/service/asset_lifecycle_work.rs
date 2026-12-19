use super::asset_tickets::{optional, text};
use crate::{
    common::delivery::lifecycle,
    domain::{
        accounts::service::user_activity_counters::refresh_asset_counters,
        affinity::service::affinity_recompute_task::asset_requests_changed,
        chat::service::chat_attachment_lifecycle::project_attachment,
    },
};
use mongodb::{
    Database,
    bson::{self, Bson, Document, doc},
    error::{Error, Result},
};
use myscoutee_base::{
    common::{changes::Changes, distinct_ids},
    domain::{
        accounts::AccountLogin,
        notifications::{NotificationDelivery, NotificationIntent, Outbox},
    },
};
use std::sync::Arc;
use tokio::time::Instant;

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct AssetEffect {
    #[serde(default)]
    profile_status: bool,
    id: String,
    revision: i64,
    actor: String,
    available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    notification: Option<NotificationIntent>,
    counter_users: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    previous_owner_user_id: Option<String>,
}

pub(super) fn prepare_asset_effect(
    asset: &Document,
    patch: &mut Document,
    actor: &str,
    reason: Option<&str>,
    notification: Option<NotificationIntent>,
    users: &[&str],
) -> Result<()> {
    let mut pending = asset
        .get_array("lifecycleWork")
        .cloned()
        .unwrap_or_default();
    if pending.len() >= 32 {
        return Err(Error::custom("asset lifecycle delivery pending"));
    }
    let work = AssetEffect {
        profile_status: false,
        id: uuid::Uuid::new_v4().to_string(),
        revision: lifecycle::next_version(asset),
        actor: actor.into(),
        available: reason.is_none(),
        reason: reason.map(str::to_owned),
        notification,
        counter_users: distinct_ids(users.iter().copied()),
        previous_owner_user_id: if text(patch, "ownerUserId") == actor
            && actor != text(asset, "ownerUserId")
        {
            optional(text(asset, "ownerUserId")).map(str::to_owned)
        } else {
            None
        },
    };
    pending.push(bson::to_bson(&work)?);
    patch.insert("lifecycleWork", pending);
    Ok(())
}
pub async fn deliver(db: &Database, asset: &Document, outbox: &Outbox<'_>) -> Result<()> {
    let id = text(asset, "assetId");
    let scoped = Outbox {
        group: optional(text(asset, "workspaceGroupId")),
        ..*outbox
    };
    let Ok(pending) = asset.get_array("lifecycleWork") else {
        return Ok(());
    };
    for raw in pending {
        let Bson::Document(value) = raw else {
            return Err(Error::custom("invalid asset lifecycle delivery"));
        };
        let work: AssetEffect = bson::from_document(value.clone())?;
        if work.id.is_empty() {
            return Err(Error::custom("missing asset lifecycle delivery id"));
        }
        if let Some(previous) = work.previous_owner_user_id {
            db.collection::<Document>("assetRequests")
                .update_many(
                    doc! {"assetId":id,"ownerUserId":previous},
                    doc! {"$set":{"ownerUserId":&work.actor}},
                )
                .await?;
        }
        project_attachment(
            db,
            "asset",
            id,
            work.revision,
            work.available,
            work.reason.as_deref().unwrap_or_default(),
        )
        .await?;
        if let Some(notice) = work.notification {
            scoped
                .enqueue_once(&format!("asset-lifecycle:{}", work.id), &notice)
                .await
                .map_err(|e| Error::custom(e.to_string()))?;
        }
        if !work.profile_status {
            asset_requests_changed(db, id, &work.actor).await?;
        }
        for uid in &work.counter_users {
            refresh_asset_counters(db, uid).await?;
        }
        lifecycle::complete(db, "assets", asset, &work.id).await?;
    }
    Ok(())
}

pub fn watch(stream: &Changes, db: Database, login: Arc<AccountLogin>, demo: bool) {
    lifecycle::watch(stream, db, "AssetLifecycleWork", "assets", move |db| {
        let login = login.clone();
        async move { recover(&db, &login.roles(demo).outbox).await }
    })
}
pub async fn recover(db: &Database, outbox: &Outbox<'_>) -> Result<Option<Instant>> {
    lifecycle::recover(
        db,
        "assets",
        doc! {"assetId":1,"workspaceGroupId":1,"lifecycleWork":1},
        |row| async move { deliver(db, &row, outbox).await },
    )
    .await
}

pub(super) async fn update_asset_snapshot(
    db: &Database,
    current: &Document,
    patch: Document,
    unset: &[&str],
) -> mongodb::error::Result<Option<Document>> {
    let filter = doc! {"_id":current.get("_id"),"updatedDate":current.get("updatedDate"),"version":current.get("version")};
    let mut update = doc! {"$set":&patch,"$inc":{"version":1_i64}};
    if !unset.is_empty() {
        let mut remove = Document::new();
        for &key in unset {
            remove.insert(key, "");
        }
        update.insert("$unset", remove);
    }
    if db
        .collection::<Document>("assets")
        .update_one(filter, update)
        .await?
        .matched_count
        == 0
    {
        return Ok(None);
    }
    let mut next = current.clone();
    next.extend(patch);
    next.insert(
        "version",
        crate::common::delivery::lifecycle::next_version(current),
    );
    for &key in unset {
        next.remove(key);
    }
    Ok(Some(next))
}
