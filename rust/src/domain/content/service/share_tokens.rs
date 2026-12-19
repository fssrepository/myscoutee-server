use crate::domain::{
    assets::service::asset_ownership, content::dto::share_token_dtos::ShareTokenCreateRequest,
    events::service::event_ownership,
};
use mongodb::{
    Database,
    bson::{Document, doc},
    error::Result,
};
use myscoutee_base::{
    common::{iso, parse_exact_instant},
    domain::chat::mapper::chat::{nullable, text},
};
use serde_json::{Value, json};
use time::{Duration, OffsetDateTime};

pub async fn create(db: &Database, request: ShareTokenCreateRequest) -> Result<String> {
    let kind = request.kind.as_deref().unwrap_or_default().trim();
    let id = request.entity_id.as_deref().unwrap_or_default().trim();
    if id.is_empty() || !matches!(kind, "event" | "asset" | "adminHelp") {
        return Ok(String::new());
    }
    let now = OffsetDateTime::now_utc();
    let token = format!("myscoutee:token:{}", uuid::Uuid::new_v4());
    db.collection::<Document>("shareTokens")
        .insert_one(doc! {
         "kind":kind,"entityId":id,"token":&token,
         "assetType":request.asset_type.as_deref().unwrap_or_default().trim(),
         "ownerUserId":request.owner_user_id.as_deref().unwrap_or_default().trim(),
         "createdAtIso":iso(now),"expiresAtIso":iso(now+Duration::hours(24))
        })
        .await?;
    Ok(token)
}

pub async fn resolve(db: &Database, token: &str) -> Result<Option<Value>> {
    let token = token.trim();
    if token.is_empty() {
        return Ok(None);
    }
    let Some(saved) = db
        .collection::<Document>("shareTokens")
        .find_one(doc! {"token":token})
        .await?
    else {
        return Ok(None);
    };
    if parse_exact_instant(text(&saved, "expiresAtIso"))
        .is_none_or(|expires| expires <= OffsetDateTime::now_utc())
    {
        return Ok(None);
    }
    let kind = saved.get_str("kind").unwrap_or_default();
    let id = text(&saved, "entityId");
    let value = match kind {
        "adminHelp" => json!({
         "kind":kind,"entityId":id,"assetType":null,"ownerUserId":text(&saved,"ownerUserId"),
         "title":"Shared help view","subtitle":"MyScoutee support session","description":"The user allowed MyScoutee admin to open their current app view.",
         "imageUrl":null,"url":id
        }),
        "event" if !id.is_empty() => {
            let Some(event) = event_ownership::shared_event(db, id).await? else {
                return Ok(None);
            };
            json!({"kind":kind,"entityId":nullable(text(&event,"sourceId")).unwrap_or(id),"assetType":null,"ownerUserId":null,
    "title":text(&event,"title"),"subtitle":text(&event,"timeframe"),"description":text(&event,"subtitle"),
    "imageUrl":text(&event,"imageUrl"),"url":text(&event,"sourceLink")})
        }
        "asset" if !id.is_empty() => {
            let Some(asset) = asset_ownership::shared_asset(db, id).await? else {
                return Ok(None);
            };
            let typ = nullable(text(&asset, "type")).unwrap_or_else(|| text(&saved, "assetType"));
            let subtitle = [typ, text(&asset, "city")]
                .into_iter()
                .filter(|v| !v.is_empty())
                .collect::<Vec<_>>()
                .join(" - ");
            json!({"kind":kind,"entityId":nullable(text(&asset,"assetId")).unwrap_or(id),"assetType":typ,"ownerUserId":text(&asset,"ownerUserId"),
    "title":text(&asset,"title"),"subtitle":subtitle,"description":nullable(text(&asset,"details")).unwrap_or_else(||text(&asset,"subtitle")),
    "imageUrl":text(&asset,"imageUrl"),"url":text(&asset,"sourceLink")})
        }
        _ => return Ok(None),
    };
    Ok(Some(value))
}
