use axum::http::StatusCode;
use futures_util::future::BoxFuture;
use myscoutee_base::common::bootstrap::env_or;
use reqwest::Client;
use serde::Deserialize;
use std::{sync::OnceLock, time::Duration};

#[derive(Deserialize)]
pub(super) struct Gateway {
    pub provider: String,
    pub connected: bool,
    #[serde(default)]
    pub credential: Option<String>,
}

pub fn demo_provider() -> BoxFuture<'static, Result<Option<String>, StatusCode>> {
    Box::pin(simulator_provider(false))
}
pub(super) async fn simulator_provider(checkout: bool) -> Result<Option<String>, StatusCode> {
    if !env_or("PAYMENT_SIMULATOR_ENABLED", "false").eq_ignore_ascii_case("true") {
        return Ok(None);
    }
    let unavailable = StatusCode::SERVICE_UNAVAILABLE;
    let invalid = StatusCode::BAD_GATEWAY;
    let gateway = configuration().await?;
    let id = gateway.provider.trim().to_ascii_lowercase();
    if id.is_empty() {
        return Err(invalid);
    }
    if checkout && id != "none" && !gateway.connected {
        return Err(unavailable);
    }
    Ok((gateway.connected && id != "none").then_some(id))
}

use reqwest::Method;
pub(super) async fn configuration() -> Result<Gateway, StatusCode> {
    let raw = simulator_request(Method::GET, &["configuration"], None).await?;
    serde_json::from_slice(&raw).map_err(|_| StatusCode::BAD_GATEWAY)
}
pub(super) async fn simulator_request(
    method: Method,
    path: &[&str],
    body: Option<serde_json::Value>,
) -> Result<Vec<u8>, StatusCode> {
    let unavailable = StatusCode::SERVICE_UNAVAILABLE;
    let invalid = StatusCode::BAD_GATEWAY;
    if !env_or("PAYMENT_SIMULATOR_ENABLED", "false").eq_ignore_ascii_case("true") {
        return Err(unavailable);
    }
    let base = env_or("PAYMENT_SIMULATOR_BASE_URL", "");
    let mut url = super::payment_simulator_endpoint::validate(&base)?;
    let key = env_or("PAYMENT_SIMULATOR_API_KEY", "");
    if !key.starts_with("sk_test_")
        || env_or("PAYMENT_SIMULATOR_REGISTRATION_CALLBACK_URL", "").is_empty()
    {
        return Err(unavailable);
    }
    static SIMULATOR: OnceLock<Result<Client, reqwest::Error>> = OnceLock::new();
    let client = SIMULATOR
        .get_or_init(|| {
            Client::builder()
                .timeout(Duration::from_secs(5))
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .build()
        })
        .as_ref()
        .map_err(|_| unavailable)?;

    {
        let mut target = url.path_segments_mut().map_err(|_| unavailable)?;
        target.pop_if_empty().push("myscoutee").push("v1");
        for segment in path {
            if matches!(*segment, "" | "." | "..") {
                return Err(StatusCode::BAD_REQUEST);
            }
            target.push(segment);
        }
    }
    let mut req = client
        .request(method, url)
        .bearer_auth(key)
        .header("content-type", "application/json");
    if let Some(body) = body {
        req = req.body(body.to_string());
    }
    let mut response = req.send().await.map_err(|_| invalid)?;
    if !response.status().is_success() {
        return Err(invalid);
    }
    let mut buffer = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| invalid)? {
        if buffer.len() + chunk.len() > 65536 {
            return Err(invalid);
        }
        buffer.extend_from_slice(&chunk);
    }

    Ok(buffer)
}

pub fn callback_authorized(header: &str) -> bool {
    use subtle::ConstantTimeEq;
    let key = env_or("PAYMENT_SIMULATOR_API_KEY", "");
    let supplied = header
        .trim()
        .strip_prefix("Bearer ")
        .unwrap_or(header)
        .trim();
    env_or("PAYMENT_SIMULATOR_ENABLED", "false").eq_ignore_ascii_case("true")
        && key.starts_with("sk_test_")
        && bool::from(key.as_bytes().ct_eq(supplied.as_bytes()))
}
#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct GatewayRegistration {
    pub id: Option<String>,
    pub status: Option<String>,
    pub url: Option<String>,
    pub provider_token: Option<String>,
    pub brand: Option<String>,
    pub last4: Option<String>,
    pub cardholder_name: Option<String>,
    pub expiry_month: Option<i32>,
    pub expiry_year: Option<i32>,
}
pub(super) async fn registration(
    id: &str,
    body: Option<serde_json::Value>,
) -> Result<GatewayRegistration, StatusCode> {
    let raw = if body.is_some() {
        simulator_request(Method::POST, &["payment-method-registrations"], body).await?
    } else {
        simulator_request(Method::GET, &["payment-method-registrations", id], None).await?
    };
    let g: GatewayRegistration =
        serde_json::from_slice(&raw).map_err(|_| StatusCode::BAD_GATEWAY)?;
    if g.id.as_deref().is_none_or(|s| s.trim().is_empty()) {
        return Err(StatusCode::BAD_GATEWAY);
    }
    Ok(g)
}

#[derive(Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayConfigurationAccess {
    url: String,
    expires_at: String,
}

pub async fn simulator_access(
    db: &mongodb::Database,
    group: Option<&str>,
    authorization: bool,
) -> Result<GatewayConfigurationAccess, StatusCode> {
    use futures_util::TryStreamExt;
    use mongodb::bson::{Document, doc};
    use serde_json::json;
    let unavailable = StatusCode::SERVICE_UNAVAILABLE;
    let invalid = StatusCode::BAD_GATEWAY;
    let (path, body) = if authorization {
        let mut users = db
            .collection::<Document>("users")
            .find(doc! {"workspaceGroupId":group})
            .projection(doc! {"userId":1})
            .await
            .map_err(|_| unavailable)?;
        let mut ids = Vec::new();
        while let Some(u) = users.try_next().await.map_err(|_| unavailable)? {
            if let Ok(id) = u.get_str("userId")
                && !id.trim().is_empty()
            {
                ids.push(id.trim().to_owned())
            }
        }
        let mut payments = db
            .collection::<Document>("payments")
            .find(doc! {"userId":{"$in":ids.clone()}})
            .projection(doc! {"checkoutSessionId":1})
            .await
            .map_err(|_| unavailable)?;
        let mut references = Vec::new();
        while let Some(p) = payments.try_next().await.map_err(|_| unavailable)? {
            if let Ok(id) = p.get_str("checkoutSessionId")
                && !id.trim().is_empty()
            {
                references.push(format!("myscoutee:{}", id.trim()));
            }
        }
        let refs = myscoutee_base::common::distinct_ids(references.iter().map(String::as_str));
        (
            "authorization-access",
            json!({"baseGroupId":group.unwrap_or("dating"),"userReferences":ids,"paymentReferences":refs}),
        )
    } else {
        ("configuration-access", json!({}))
    };
    let bytes = simulator_request(Method::POST, &[path], Some(body)).await?;
    let access: GatewayConfigurationAccess = serde_json::from_slice(&bytes).map_err(|_| invalid)?;
    if access.url.trim().is_empty() || access.expires_at.trim().is_empty() {
        return Err(invalid);
    }
    Ok(access)
}
