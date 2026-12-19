use futures_util::TryStreamExt;
use futures_util::future::BoxFuture;
use mongodb::{
    Database,
    bson::{Document, doc},
};
use myscoutee_base::common::{iso, name_uuid};
use myscoutee_base::domain::integrations::{
    repository::queries, service::integration_webhook::Webhooks,
};
use time::OffsetDateTime;

pub fn disable_token_webhooks(
    db: Database,
    id: String,
) -> BoxFuture<'static, mongodb::error::Result<()>> {
    Box::pin(async move {
        db.collection::<Document>("integrationWebhookSubscriptions")
            .update_many(
                doc! {"tokenId":id},
                doc! {"$set":{"enabled":false,"updatedAtIso":iso(OffsetDateTime::now_utc())}},
            )
            .await?;
        Ok(())
    })
}

use axum::http::StatusCode;
use myscoutee_base::{
    common::bootstrap::Error,
    domain::integrations::{
        IntegrationClientIdentity, IntegrationWebhookDelivery,
        service::{
            integration_token::webhook_active,
            mcp_event_callback::public_address,
            mcp_event_catalog::{ASSET_CHANGED, EVENT_CHANGED, EVENT_ENCOUNTERS},
        },
    },
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::net::SocketAddr;
use uuid::Uuid;
pub(super) const SUBSCRIPTIONS: &str = "integrationWebhookSubscriptions";

pub async fn ensure_indexes(db: &Database) -> Result<(), Error> {
    use mongodb::{IndexModel, options::IndexOptions};
    let indexes = [
        IndexModel::builder()
            .keys(doc! {"tokenId":1,"clientId":1})
            .options(
                IndexOptions::builder()
                    .name("integration_webhook_token_client".to_owned())
                    .unique(true)
                    .build(),
            )
            .build(),
        IndexModel::builder()
            .keys(doc! {"ownerUserId":1,"enabled":1})
            .options(
                IndexOptions::builder()
                    .name("integration_webhook_owner_enabled".to_owned())
                    .build(),
            )
            .build(),
    ];
    db.collection::<Document>(SUBSCRIPTIONS)
        .create_indexes(indexes)
        .await?;
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Watch {
    callback_url: Option<String>,
    events: Option<Vec<String>>,
    enabled: Option<bool>,
}
fn watch_types(values: Vec<String>) -> Result<Vec<String>, StatusCode> {
    if values.is_empty() {
        return Ok(vec![EVENT_CHANGED.into(), ASSET_CHANGED.into()]);
    }
    let mut result = Vec::new();
    for value in values {
        let event = value.trim();
        if !matches!(event, EVENT_CHANGED | ASSET_CHANGED | EVENT_ENCOUNTERS) {
            return Err(StatusCode::BAD_REQUEST);
        }
        if !result.iter().any(|v| v == event) {
            result.push(event.to_owned())
        }
    }
    Ok(result)
}
async fn watch_url(value: &str) -> Result<(reqwest::Url, Vec<SocketAddr>), Error> {
    let enabled = |key: &str| std::env::var(key).is_ok_and(|v| v.eq_ignore_ascii_case("true"));
    let invalid = "invalid callback URL";
    let raw = value.trim();
    if raw.contains(['#', '\\']) || raw.chars().any(|c| c.is_ascii_whitespace()) {
        return Err(invalid.into());
    }
    let authority = raw
        .split_once("://")
        .ok_or(invalid)?
        .1
        .split(['/', '?'])
        .next()
        .ok_or(invalid)?;
    if authority.is_empty() || authority.contains('@') {
        return Err(invalid.into());
    }
    let url = reqwest::Url::parse(raw)?;
    if url.scheme() != "https"
        && !(url.scheme() == "http" && enabled("INTEGRATION_WEBHOOK_ALLOW_HTTP"))
    {
        return Err(invalid.into());
    }
    let host = url.host_str().ok_or(invalid)?.trim_matches(['[', ']']);
    if enabled("INTEGRATION_WEBHOOK_ALLOW_PRIVATE_ADDRESSES") {
        return Ok((url, Vec::new()));
    }
    let addresses: Vec<_> =
        tokio::net::lookup_host((host, url.port_or_known_default().ok_or(invalid)?))
            .await?
            .collect();
    if addresses.is_empty() || addresses.iter().any(|v| !public_address(v.ip())) {
        return Err(invalid.into());
    }
    Ok((url, addresses))
}

pub fn configure(
    db: Database,
    client: IntegrationClientIdentity,
    body: Value,
) -> BoxFuture<'static, Result<Value, StatusCode>> {
    Box::pin(async move {
        let input: Watch = serde_json::from_value(body).map_err(|_| StatusCode::BAD_REQUEST)?;
        let rows = db.collection::<Document>(SUBSCRIPTIONS);
        let filter = doc! {"tokenId":client.token_id,"clientId":client.client_id,"ownerUserId":client.owner_user_id};
        let now = iso(OffsetDateTime::now_utc());
        if input.enabled == Some(false) {
            rows.update_one(filter, doc! {"$set":{"enabled":false,"updatedAtIso":now}})
                .await
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
            return Ok(json!({"enabled":false,"callbackUrl":null,"events":[]}));
        }
        let events = watch_types(input.events.unwrap_or_default())?;
        let url = input.callback_url.unwrap_or_default();
        let target = url.trim();
        watch_url(target)
            .await
            .map_err(|_| StatusCode::BAD_REQUEST)?;
        let update = doc! {"$set":{"enabled":true,"callbackUrl":target,"eventTypes":events.clone(),"updatedAtIso":&now},"$setOnInsert":{"_id":Uuid::new_v4().to_string(),"createdAtIso":&now}};
        rows.update_one(filter,update).upsert(true).await.map_err(|e|{
   use mongodb::error::{ErrorKind,WriteFailure};
   if matches!(e.kind.as_ref(),ErrorKind::Write(WriteFailure::WriteError(w)) if w.code==11000){StatusCode::CONFLICT}else{StatusCode::SERVICE_UNAVAILABLE}
  })?;
        Ok(json!({"enabled":true,"callbackUrl":target,"events":events}))
    })
}

pub fn send<'a>(
    db: &'a Database,
    d: &'a IntegrationWebhookDelivery,
) -> BoxFuture<'a, Result<u16, Error>> {
    Box::pin(async move {
        let Some(sub) = db
            .collection::<Document>(SUBSCRIPTIONS)
            .find_one(doc! {"_id":&d.subscription_id,"ownerUserId":&d.owner_user_id,"enabled":true})
            .await?
        else {
            return Ok(0);
        };
        if !webhook_active(
            db,
            &d.owner_user_id,
            sub.get_str("tokenId").unwrap_or_default(),
        )
        .await?
        {
            return Ok(0);
        }
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            let (url, addresses) =
                watch_url(sub.get_str("callbackUrl").unwrap_or_default()).await?;
            let mut client = reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none());
            if !addresses.is_empty() {
                client =
                    client.resolve_to_addrs(url.host_str().ok_or("invalid callback")?, &addresses)
            }
            let mut response = client
                .build()?
                .post(url)
                .header("Accept", "application/json")
                .header("Content-Type", "application/json")
                .header("User-Agent", "MyScoutee-Webhook/1.0.1")
                .header("X-MyScoutee-Webhook-Id", &d.id)
                .body(d.payload_json.clone())
                .send()
                .await
                .map_err(|e| e.without_url())?;
            while response.chunk().await?.is_some() {}
            Ok::<_, Error>(response.status().as_u16())
        })
        .await?
    })
}

pub(super) struct WebhookAudience<'a> {
    db: &'a Database,
    owner: &'a str,
    name: &'a str,
    pub(super) subscriptions: Vec<String>,
}

impl<'a> WebhookAudience<'a> {
    pub(super) async fn active(
        db: &'a Database,
        owner: &'a str,
        name: &'a str,
    ) -> Result<Self, Error> {
        let mut rows = db
            .collection::<Document>(SUBSCRIPTIONS)
            .find(doc! {"ownerUserId":owner,"enabled":true,"eventTypes":name})
            .projection(doc! {"tokenId":1})
            .await?;
        let mut subscriptions = Vec::new();
        while let Some(row) = rows.try_next().await? {
            if let (Ok(id), Ok(token)) = (row.get_str("_id"), row.get_str("tokenId"))
                && webhook_active(db, owner, token).await?
            {
                subscriptions.push(id.to_owned())
            }
        }
        Ok(Self {
            db,
            owner,
            name,
            subscriptions,
        })
    }

    pub(super) async fn enqueue(
        &self,
        kind: &str,
        id: &str,
        resource: &Value,
        key: Option<&str>,
        summary: bool,
    ) -> Result<(), Error> {
        use mongodb::error::{ErrorKind, WriteFailure};
        if summary {
            Webhooks {
                db: self.db,
                product: true,
            }
            .enqueue_events(self.owner, self.name, kind, id, resource, key)
            .await?;
        }
        let deliveries = self
            .db
            .collection::<IntegrationWebhookDelivery>(IntegrationWebhookDelivery::COLLECTION);
        for sub in &self.subscriptions {
            let delivery_id = key
                .map(|k| name_uuid(&format!("{}:{sub}:{k}", self.name)))
                .unwrap_or_else(|| Uuid::new_v4().to_string());
            let stamp = iso(OffsetDateTime::now_utc());
            let payload = json!({"deliveryId":delivery_id,"type":self.name,"occurredAt":stamp,"resource":resource});
            let row = IntegrationWebhookDelivery {
                id: delivery_id,
                subscription_id: sub.clone(),
                owner_user_id: self.owner.into(),
                event_type: self.name.into(),
                resource_type: kind.into(),
                resource_external_id: id.into(),
                payload_json: payload.to_string(),
                status: "PENDING".into(),
                attempt_count: Some(0),
                next_attempt_at_iso: stamp.clone(),
                created_at_iso: stamp,
                ..Default::default()
            };
            if let Err(e) = deliveries.insert_one(row).await
                && (key.is_none()
                    || !matches!(e.kind.as_ref(),ErrorKind::Write(WriteFailure::WriteError(w)) if w.code==11000))
            {
                return Err(e.into());
            }
        }
        Ok(())
    }
}

pub(super) async fn enqueue_encounters(db: &Database, owner: &str, id: &str) -> Result<(), Error> {
    let audience = WebhookAudience::active(db, owner, EVENT_ENCOUNTERS).await?;
    if audience.subscriptions.is_empty()
        && !queries::has_subscription(db, owner, EVENT_ENCOUNTERS, mongodb::bson::DateTime::now())
            .await?
    {
        return Ok(());
    }
    let mut result =
        super::integration_event_query::completed_encounters(db, owner, id, 0, i32::MAX)
            .await
            .map_err(|s| format!("completed encounters unavailable ({s})"))?;
    let Value::Array(pairs) = result["pairs"].take() else {
        return Err("missing encounter pairs".into());
    };
    let revision = &result["revision"].to_string();
    for offset in (0..pairs.len().max(1)).step_by(1000) {
        let end = pairs.len().min(offset + 1000);
        result["offset"] = json!(offset);
        result["pairs"] = json!(pairs[offset..end]);
        result["nextOffset"] = json!((end < pairs.len()).then_some(end));
        let key = format!("{id}:{revision}:{offset}");
        audience
            .enqueue("event", id, &result, Some(&key), offset == 0)
            .await?;
    }
    Ok(())
}
