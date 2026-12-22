use super::super::service::operator_registry::{OperatorRegistry, RegistryRequest};
use crate::domain::registry::Registry;
use axum::{
    Extension, Json, Router,
    body::Bytes,
    http::StatusCode,
    routing::{get, post},
};
use myscoutee_base::domain::accounts::{AccountLogin, auth::Operator};
use myscoutee_base::{common::bootstrap::header, domain::localization::Cache};
use std::sync::Arc;
use tokio::sync::Mutex;

struct Realms([Mutex<Registry>; 2]);

pub fn routes(login: Arc<AccountLogin>, labels: [Cache; 2]) -> Router {
    Router::new()
        .merge(super::operator_measurement::routes())
        .route("/operator/registry", get(handle))
        .route("/operator/network/actions", post(handle))
        .route("/operator/claim", get(handle).post(handle))
        .route("/operator/claim/redeem", post(handle))
        .route("/operator/claim/withdraw", post(handle))
        .route("/operator/claim/client-token", post(handle))
        .route("/operator/claim/client-token/revoke", post(handle))
        .route("/operator/claim/group-link/revoke", post(handle))
        .route("/operator/deployment/deactivate", post(handle))
        .route("/operator/deployment/reactivate", post(handle))
        .route("/operator/announcements", get(handle))
        .route("/operator/leaderboard", get(handle))
        .route(
            "/operator/leaderboard/groups/{groupId}/deployments",
            get(handle),
        )
        .route("/operator/registry/inspect", post(handle))
        .route("/operator/registry/confirm", post(handle))
        .route("/operator/registry/register", post(handle))
        .route("/operator/registry/retry", post(handle))
        .route("/operator/registry/disconnect", post(handle))
        .layer(Extension(labels))
        .layer(Extension(Arc::new(Realms([
            Mutex::new(Registry::load(false)),
            Mutex::new(Registry::load(true)),
        ]))))
        .with_state(login)
}

async fn handle(
    Operator(a): Operator,
    Extension(realms): Extension<Arc<Realms>>,
    Extension(labels): Extension<[Cache; 2]>,
    headers: axum::http::HeaderMap,
    method: axum::http::Method,
    uri: axum::http::Uri,
    group: Option<axum::extract::Path<String>>,
    body: Bytes,
) -> Result<impl axum::response::IntoResponse, StatusCode> {
    let q = if body.is_empty() || !uri.path().starts_with("/operator/registry/") {
        RegistryRequest::default()
    } else {
        serde_json::from_slice::<Option<RegistryRequest>>(&body)
            .map_err(|_| StatusCode::BAD_REQUEST)?
            .unwrap_or_default()
    };
    let actor = &a.principal.actor;
    let user = [actor.user_id.trim(), actor.email.trim(), "operator"]
        .into_iter()
        .find(|s| !s.is_empty())
        .unwrap();
    // Complete archive publication and the settings update even if the caller disconnects.
    if uri.path() == "/operator/registry/disconnect" {
        let actor = user.to_owned();
        let result = tokio::spawn(async move {
            let i = usize::from(a.demo);
            let config = realms.0[i].lock().await;
            OperatorRegistry {
                db: &a.db,
                config: &config,
                actor: &actor,
                labels: &labels[i]
                    .messages(header(&headers, "accept-language"))
                    .await,
                accept: header(&headers, "accept-language"),
            }
            .disconnect()
            .await
        })
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)??;
        return Ok(([("cache-control", "no-store")], Json(result)));
    }
    let config = realms.0[usize::from(a.demo)].lock().await;
    let s = OperatorRegistry {
        db: &a.db,
        config: &config,
        actor: user,
        labels: &labels[usize::from(a.demo)]
            .messages(header(&headers, "accept-language"))
            .await,
        accept: header(&headers, "accept-language"),
    };
    let result = match uri.path() {
        "/operator/registry" => s.status().await?,
        "/operator/claim" if method == axum::http::Method::GET => s.claim_overview().await?,
        "/operator/claim" => {
            super::operator_network::claim(
                &s,
                &body,
                header(&headers, "idempotency-key"),
                a.principal.user.as_ref(),
            )
            .await?
        }
        "/operator/claim/redeem" => super::operator_network::redeem(&s, &body).await?,
        "/operator/registry/inspect" => s.inspect(q).await?,
        "/operator/registry/confirm" => s.confirm(q).await?,
        "/operator/registry/register" => s.register(q).await?,
        "/operator/registry/retry" => s.retry().await?,

        _ => {
            super::operator_network::handle(&s, &uri, group.as_deref().map(String::as_str), &body)
                .await?
        }
    };
    Ok(([("cache-control", "no-store")], Json(result)))
}
