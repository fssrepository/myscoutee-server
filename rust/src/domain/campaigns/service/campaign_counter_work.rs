use super::campaigns::CAMPAIGNS;
use crate::domain::{
    accounts::repository::account_menu_counter::apply_menu_change,
    campaigns::mapper::campaign::{id, item},
};
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
    error::{ErrorKind, WriteFailure},
};
use myscoutee_base::{
    common::{
        changes::{Changes, Subscription},
        mongo_id, receipt_id,
    },
    domain::{accounts::count, chat::mapper::chat::text},
};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::time::Instant;

const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;
const CONFLICT: StatusCode = StatusCode::CONFLICT;
fn bucket(status: &str) -> Result<&'static str, StatusCode> {
    match status {
        "published" => Ok("campaignsPublished"),
        "draft" => Ok("campaignsDrafts"),
        "trash" => Ok("campaignsTrash"),
        _ => Err(STORAGE),
    }
}
pub(super) fn number(row: &Document, key: &str) -> Option<i64> {
    row.get_i64(key)
        .ok()
        .or_else(|| row.get_i32(key).ok().map(i64::from))
}
async fn finish(db: &Database, row: &Document) -> Result<(), StatusCode> {
    let change = row.get_document("counterChange").map_err(|_| STORAGE)?;
    let revision = number(change, "revision").ok_or(STORAGE)?;
    apply_menu_change(
        db,
        text(change, "userId"),
        Some(text(change, "workspaceGroupId")),
        text(change, "sourceKey"),
        revision,
        change.get_document("deltas").map_err(|_| STORAGE)?,
    )
    .await?;
    db.collection::<Document>(CAMPAIGNS)
        .update_one(
            doc! {"_id":mongo_id::value(&id(row)),"counterChange.revision":revision},
            doc! {"$unset":{"counterChange":""}},
        )
        .await
        .map_err(|_| STORAGE)?;
    Ok(())
}
pub(super) async fn persist(
    db: &Database,
    mut row: Document,
    old: Option<&Document>,
) -> Result<Document, StatusCode> {
    let mut deltas = Document::new();
    let mut revision = 0;
    let mut version = 0;
    if let Some(previous) = old {
        if previous.get_document("counterChange").is_ok() {
            finish(db, previous).await?
        }
        revision = number(previous, "counterRevision").unwrap_or_default();
        version = number(previous, "version").map_or(0, |v| v + 1);
        if revision > 0 {
            deltas.insert(bucket(text(previous, "status"))?, -1);
        }
    }
    let key = bucket(text(&row, "status"))?;
    deltas.insert(key, deltas.get_i32(key).unwrap_or_default() + 1);
    let source = format!("campaign-{}", receipt_id(&id(&row)));
    let change = doc! {"userId":text(&row,"ownerUserId"),"workspaceGroupId":text(&row,"workspaceGroupId"),"sourceKey":source,"revision":revision+1,"deltas":deltas};
    row.insert("counterRevision", revision + 1);
    row.insert("counterChange", change);
    row.insert("version", version);
    let c = db.collection::<Document>(CAMPAIGNS);
    if let Some(previous) = old {
        let filter =
            doc! {"_id":mongo_id::value(&id(previous)),"version":number(previous,"version")};
        let saved = c.replace_one(filter, &row).await.map_err(|_| STORAGE)?;
        if saved.matched_count != 1 {
            return Err(CONFLICT);
        }
    } else if let Err(e) = c.insert_one(&row).await {
        return Err(match e.kind.as_ref() {
            ErrorKind::Write(WriteFailure::WriteError(e)) if e.code == 11000 => CONFLICT,
            ErrorKind::Command(e) if e.code == 11000 => CONFLICT,
            _ => STORAGE,
        });
    }
    finish(db, &row).await?;
    Ok(row)
}
pub(super) async fn save_result(
    db: &Database,
    viewer: &Document,
    row: Document,
    old: Option<&Document>,
) -> Result<Value, StatusCode> {
    let saved = persist(db, row, old).await?;
    let filter = doc! {"userId":text(&saved,"ownerUserId"),"workspaceGroupId":text(&saved,"workspaceGroupId")};
    let owner = db
        .collection::<Document>("users")
        .find_one(filter)
        .projection(
            doc! {"name":1,"city":1,"images":{"$slice":1},"locationCoordinates":1,"menuCounters":1},
        )
        .await
        .map_err(|_| STORAGE)?
        .ok_or(STORAGE)?;
    let mut result = item(&saved, &owner, viewer, None);
    let empty = Document::new();
    let menu = owner.get_document("menuCounters").unwrap_or(&empty);
    result["ownCounters"] = json!({"published":count(menu,"campaignsPublished"),"draft":count(menu,"campaignsDrafts"),"trash":count(menu,"campaignsTrash")});
    Ok(result)
}
pub fn watch(stream: &Changes, db: Database) {
    stream.watch(Subscription {
        name: "CampaignCounterWork",
        collections: vec![CAMPAIGNS],
        fields: vec!["counterChange", "counterRevision"],
        disconnect: None,
        before_wakeup: None,
        run: Arc::new(move || {
            let db = db.clone();
            Box::pin(async move { recover(&db).await })
        }),
    })
}
pub async fn recover(db: &Database) -> mongodb::error::Result<Option<Instant>> {
    let pending = doc! {"$or":[{"counterChange":{"$ne":null}},{"counterRevision":{"$exists":false}},{"counterRevision":0}]};
    let c = db.collection::<Document>(CAMPAIGNS);
    let mut rows = c.find(pending.clone()).limit(20).await?;
    let mut found = false;
    while let Some(row) = rows.try_next().await? {
        found = true;
        let result = if row.get_document("counterChange").is_ok() {
            finish(db, &row).await
        } else {
            persist(db, row.clone(), Some(&row)).await.map(|_| ())
        };
        if result.is_err() {
            eprintln!("Campaign counter work remains pending for {}", id(&row));
        }
    }
    if !found {
        return Ok(None);
    }
    let remaining = c.find_one(pending).projection(doc! {"_id":1}).await?;
    Ok(remaining.map(|_| Instant::now() + Duration::from_secs(10)))
}
