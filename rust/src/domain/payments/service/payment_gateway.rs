use super::deployment_payment_credential_resolver::{Gateway, client};
use axum::http::StatusCode;
use reqwest::{Method, RequestBuilder};
use serde::de::DeserializeOwned;

pub struct AuthorizationResult {
    pub provider: &'static str,
    pub checkout_id: String,
    pub authorization_id: String,
    pub status: &'static str,
    pub amount: f64,
    pub currency: String,
    pub action_url: String,
    pub capture_before_iso: String,
    pub provider_status: String,
}
pub struct RefundResult {
    pub provider: &'static str,
    pub authorization_id: String,
    pub refund_id: String,
    pub status: &'static str,
    pub amount: f64,
    pub currency: String,
    pub provider_status: String,
}
impl Gateway {
    pub(super) fn request(&self, method: Method, path: &str) -> Result<RequestBuilder, StatusCode> {
        let mut url = self.endpoint.clone();
        {
            let mut segments = url
                .path_segments_mut()
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
            segments.pop_if_empty();
            for segment in path.split('/') {
                if matches!(segment, "" | "." | "..") {
                    return Err(StatusCode::BAD_REQUEST);
                }
                segments.push(segment);
            }
        }
        Ok(client()?.request(method, url))
    }
}
pub(super) async fn execute<T: DeserializeOwned>(req: RequestBuilder) -> Result<T, StatusCode> {
    let invalid = StatusCode::BAD_GATEWAY;
    let mut resp = req.send().await.map_err(|_| invalid)?;
    if !resp.status().is_success() {
        return Err(invalid);
    }
    let mut data = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|_| invalid)? {
        if data.len() + chunk.len() > 1024 * 1024 {
            return Err(invalid);
        }
        data.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&data).map_err(|_| invalid)
}
