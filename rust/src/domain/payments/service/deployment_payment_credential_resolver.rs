use super::{
    event_checkout_basket::text, payment_simulator_endpoint,
    payment_simulator_registration_client::configuration,
};
use axum::http::StatusCode;
use mongodb::{
    Database,
    bson::{self, Bson, Document, doc},
};
use myscoutee_base::{
    common::bootstrap::env_or,
    domain::platform::{SecretEncryption, service::DeploymentSecrets},
};
use reqwest::{Client, Url};
use std::{sync::OnceLock, time::Duration};

pub struct Gateway {
    pub(super) provider: String,
    pub(super) endpoint: Url,
    pub(super) credential: String,
    pub(super) public_url: String,
    pub(super) merchant: String,
}
pub(super) fn client() -> Result<&'static Client, StatusCode> {
    static HTTP: OnceLock<Result<Client, reqwest::Error>> = OnceLock::new();
    HTTP.get_or_init(|| {
        Client::builder()
            .timeout(Duration::from_secs(20))
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
    })
    .as_ref()
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}

pub async fn resolve_gateway(
    db: &Database,
    demo: bool,
    provider: &str,
    routing: bool,
) -> Result<Gateway, StatusCode> {
    let unavailable = StatusCode::SERVICE_UNAVAILABLE;
    let provider = provider.trim().to_ascii_lowercase();
    let live = match provider.as_str() {
        "stripe" => "https://api.stripe.com",
        "barion" => "https://api.barion.com",
        _ => return Err(StatusCode::BAD_REQUEST),
    };
    let setting = |k: &str| {
        std::env::var(format!("PAYMENT_{}_{k}", provider.to_ascii_uppercase()))
            .unwrap_or_default()
            .trim()
            .to_owned()
    };
    let (endpoint, credential, public_url, merchant) = if demo {
        if !env_or("PAYMENT_SIMULATOR_ENABLED", "false").eq_ignore_ascii_case("true")
            || !setting("TEST_GATEWAY_ENABLED").eq_ignore_ascii_case("true")
        {
            return Err(unavailable);
        }
        let endpoint = payment_simulator_endpoint::validate(&setting("API_BASE_URL"))?;
        let cfg = configuration().await?;
        let credential = cfg
            .credential
            .as_deref()
            .unwrap_or_default()
            .trim()
            .to_owned();
        if !cfg.connected
            || !cfg.provider.trim().eq_ignore_ascii_case(&provider)
            || provider == "stripe" && !credential.starts_with("sk_test_")
        {
            return Err(unavailable);
        }
        (
            endpoint,
            credential,
            env_or("PAYMENT_SIMULATOR_APPLICATION_BASE_URL", "")
                .trim_end_matches('/')
                .to_owned(),
            env_or("PAYMENT_SIMULATOR_BARION_MERCHANT_ACCOUNT", ""),
        )
    } else {
        let row = db
            .collection::<Document>("deploymentConfigurations")
            .find_one(doc! {"_id":"deployment-configuration"})
            .projection(doc! {"payment":1})
            .await
            .map_err(|_| unavailable)?
            .unwrap_or_default();
        let p = row
            .get_document("payment")
            .ok()
            .filter(|v| text(v, "providerId").eq_ignore_ascii_case(&provider));
        let credential = match p.and_then(|v| v.get("credentialEnvelope")) {
            None | Some(Bson::Null) => setting("API_KEY"),
            Some(value) => {
                let envelope = bson::from_bson(value.clone()).map_err(|_| unavailable)?;
                DeploymentSecrets
                    .decrypt(&format!("payment-credential/{provider}"), &envelope)
                    .map_err(|_| unavailable)?
            }
        };
        (
            Url::parse(live).map_err(|_| unavailable)?,
            credential,
            p.map(|v| text(v, "publicBaseUrl"))
                .unwrap_or_default()
                .to_owned(),
            p.map(|v| text(v, "merchantAccount"))
                .unwrap_or_default()
                .to_owned(),
        )
    };
    if credential.is_empty()
        || routing && (public_url.is_empty() || provider == "barion" && merchant.is_empty())
    {
        return Err(unavailable);
    }
    Ok(Gateway {
        provider,
        endpoint,
        credential,
        public_url,
        merchant,
    })
}
