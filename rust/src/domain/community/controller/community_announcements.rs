use super::super::service::community_announcements as announcements;
use super::community_cases::{Identity, actor};
use axum::{
    Json, Router,
    extract::{Path, Query},
    http::StatusCode,
    routing::get,
};
use myscoutee_base::domain::accounts::{AccountLogin, auth::Authenticated};
use serde_json::Value;
use std::sync::Arc;
pub(super) fn routes() -> Router<Arc<AccountLogin>> {
    Router::new()
        .route("/community-announcements", get(page).post(save))
        .route(
            "/community-announcements/{id}/action",
            axum::routing::post(action),
        )
        .route("/community-announcements/{id}", get(detail))
}
async fn detail(
    a: Authenticated,
    Path(id): Path<String>,
    _: Query<Identity>,
) -> Result<Json<Value>, StatusCode> {
    announcements::detail(&a.db, actor(&a).await?, &id)
        .await
        .map(Json)
}
async fn page(
    a: Authenticated,
    Query(q): Query<announcements::Query>,
) -> Result<Json<Value>, StatusCode> {
    announcements::page(&a.db, actor(&a).await?, q)
        .await
        .map(Json)
}

use crate::domain::groups::api::base_groups::BASE_IDS;
use axum::extract::{State, rejection::JsonRejection};
async fn save(
    State(login): State<Arc<AccountLogin>>,
    a: Authenticated,
    req: Result<Json<announcements::Save>, JsonRejection>,
) -> Result<Json<Value>, StatusCode> {
    let Json(req) = req.map_err(|_| StatusCode::BAD_REQUEST)?;
    let mut outbox = login.roles(a.demo).outbox;
    outbox.group = Some(BASE_IDS[1]);
    let profile = a
        .principal
        .user
        .as_ref()
        .and_then(|u| u.get_str("userId").ok())
        .ok_or(StatusCode::UNAUTHORIZED)?;
    announcements::save(&a.db, actor(&a).await?, profile, req, &outbox)
        .await
        .map(Json)
}
async fn action(
    State(login): State<Arc<AccountLogin>>,
    a: Authenticated,
    Path(id): Path<String>,
    req: Result<Json<announcements::Command>, JsonRejection>,
) -> Result<Json<Value>, StatusCode> {
    let Json(req) = req.map_err(|_| StatusCode::BAD_REQUEST)?;
    let mut outbox = login.roles(a.demo).outbox;
    outbox.group = Some(BASE_IDS[1]);
    announcements::action(&a.db, actor(&a).await?, &id, req, &outbox)
        .await
        .map(Json)
}
