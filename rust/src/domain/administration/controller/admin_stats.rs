use super::super::{
    dto::admin_dtos::{AdminMonitoringState, AdminStatsDashboard},
    service::{admin_monitoring, admin_stats, administrative_actor},
};
use axum::{
    Extension, Json, Router,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    routing::get,
};
use myscoutee_base::{
    common::bootstrap::header,
    domain::{
        accounts::{AccountLogin, auth::Authenticated},
        localization::Cache,
    },
};
use serde::Deserialize;
use std::sync::Arc;
pub fn routes(login: Arc<AccountLogin>, labels: [Cache; 2]) -> Router {
    Router::new()
        .route("/admin/stats", get(stats))
        .route("/admin/monitoring", get(monitoring))
        .layer(Extension(labels))
        .with_state(login)
}
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Target {
    admin_user_id: String,
    filter: String,
}
async fn stats(
    State(login): State<Arc<AccountLogin>>,
    a: Authenticated,
    Extension(labels): Extension<[Cache; 2]>,
    Query(q): Query<Target>,
    headers: HeaderMap,
) -> Result<Json<AdminStatsDashboard>, StatusCode> {
    let actor = administrative_actor::resolve(&login, &a, &q.admin_user_id).await?;
    let catalog = labels[usize::from(a.demo)]
        .messages(header(&headers, "accept-language"))
        .await
        .snapshot();
    let accept = header(&headers, "accept-language");
    admin_stats::dashboard(&a.db, actor.group.as_deref(), |key| {
        catalog
            .request_message(accept, key)
            .unwrap_or_default()
            .into()
    })
    .await
    .map(Json)
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}
async fn monitoring(
    State(login): State<Arc<AccountLogin>>,
    a: Authenticated,
    Query(q): Query<Target>,
) -> Result<Json<AdminMonitoringState>, StatusCode> {
    let actor = administrative_actor::resolve(&login, &a, &q.admin_user_id).await?;
    admin_monitoring::monitoring_state(&a.db, actor.group.as_deref(), &q.filter)
        .await
        .map(Json)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}
