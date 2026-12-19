use super::super::service::campaigns;
use axum::{
    Json, Router,
    extract::{Path, Query},
    http::StatusCode,
    routing::get,
};
use mongodb::bson::Document;
use myscoutee_base::domain::accounts::{AccountLogin, auth::Authenticated};
use serde::Deserialize;
use serde_json::Value;
use std::sync::Arc;
pub fn routes(login: Arc<AccountLogin>) -> Router {
    Router::new()
        .route("/campaigns", get(page).post(save))
        .route("/campaigns/{id}/action", axum::routing::post(action))
        .route("/campaigns/history", get(history))
        .route("/campaigns/{id}", get(detail))
        .with_state(login)
}
async fn viewer(a: &Authenticated) -> Result<Document, StatusCode> {
    campaigns::actor(
        &a.db,
        a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?,
    )
    .await
}
#[derive(Deserialize)]
struct Identity {
    #[serde(rename = "userId")]
    _user_id: String,
}
async fn detail(
    a: Authenticated,
    Path(id): Path<String>,
    _: Query<Identity>,
) -> Result<Json<Value>, StatusCode> {
    campaigns::detail(&a.db, &viewer(&a).await?, &id)
        .await
        .map(Json)
}
async fn page(
    a: Authenticated,
    Query(q): Query<campaigns::Query>,
) -> Result<Json<Value>, StatusCode> {
    campaigns::page(&a.db, &viewer(&a).await?, q)
        .await
        .map(Json)
}
async fn history(
    a: Authenticated,
    Query(q): Query<campaigns::Query>,
) -> Result<Json<Value>, StatusCode> {
    campaigns::history(&a.db, &viewer(&a).await?, q)
        .await
        .map(Json)
}

use axum::extract::rejection::JsonRejection;
async fn save(
    a: Authenticated,
    r: Result<Json<campaigns::Save>, JsonRejection>,
) -> Result<Json<Value>, StatusCode> {
    let Json(req) = r.map_err(|_| StatusCode::BAD_REQUEST)?;
    campaigns::save(&a.db, &viewer(&a).await?, req)
        .await
        .map(Json)
}
#[derive(Deserialize)]
struct Command {
    action: String,
}
async fn action(
    a: Authenticated,
    Path(id): Path<String>,
    r: Result<Json<Command>, JsonRejection>,
) -> Result<Json<Value>, StatusCode> {
    let Json(cmd) = r.map_err(|_| StatusCode::BAD_REQUEST)?;
    campaigns::action(&a.db, &viewer(&a).await?, &id, &cmd.action)
        .await
        .map(Json)
}
