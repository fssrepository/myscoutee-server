use super::super::service::administrative_actor;
use crate::domain::affinity::service::{
    admin_affinity_graph::GraphQuery, admin_affinity_graph_layout::query,
};
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::{StatusCode, Uri},
    routing::{get, post},
};
use myscoutee_base::domain::accounts::{AccountLogin, auth::Authenticated};
use serde::Deserialize;
use serde_json::Value;
use std::sync::Arc;
pub fn routes(login: Arc<AccountLogin>) -> Router {
    Router::new()
        .route("/admin/affinity-graph/full", get(handle))
        .route("/admin/affinity-graph/meta", get(handle))
        .route("/admin/affinity-graph/forests", get(handle))
        .route("/admin/affinity-graph/tiles", get(handle))
        .route(
            "/admin/affinity-graph/members/{userId}/neighborhood",
            get(handle),
        )
        .route("/admin/affinity-graph/layout/rebuild", post(handle))
        .with_state(login)
}
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Target {
    user_id: String,
}
async fn handle(
    State(login): State<Arc<AccountLogin>>,
    a: Authenticated,
    Path(target): Path<Target>,
    Query(mut q): Query<GraphQuery>,
    uri: Uri,
) -> Result<Json<Value>, StatusCode> {
    let actor = administrative_actor::resolve(&login, &a, &q.admin_user_id).await?;
    q.user_id = target.user_id;
    let view = uri.path().rsplit('/').next().unwrap_or_default();
    query(&a.db, actor.group.as_deref(), view, &q)
        .await
        .map(Json)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}
