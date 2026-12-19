use super::super::service::case_appointments as appointments;
use super::community_cases::actor;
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
        .route("/service-offerings/calendar", get(calendar))
        .route("/community-cases/{id}/appointments", get(slots).post(save))
        .route(
            "/community-cases/{id}/appointments/{appointment}/cancel",
            axum::routing::post(cancel),
        )
}
async fn slots(
    a: Authenticated,
    Path(id): Path<String>,
    Query(q): Query<appointments::Query>,
) -> Result<Json<Value>, StatusCode> {
    appointments::slots(&a.db, actor(&a).await?, &id, q)
        .await
        .map(Json)
}

use super::community_cases::notify_case;
use axum::{
    Extension,
    extract::{State, rejection::JsonRejection},
};
use myscoutee_base::domain::chat::controller::chats::ChatState;

async fn save(
    State(login): State<Arc<AccountLogin>>,
    Extension(state): Extension<ChatState>,
    a: Authenticated,
    Path(id): Path<String>,
    req: Result<Json<appointments::Selection>, JsonRejection>,
) -> Result<Json<Value>, StatusCode> {
    let Json(req) = req.map_err(|_| StatusCode::BAD_REQUEST)?;
    let actor = actor(&a).await?;
    let (result, change) = appointments::save(&a.db, actor, &id, &req).await?;
    notify_case(&login, state, &a, actor, &change, Some(&req.operation_id)).await?;
    Ok(Json(result))
}
#[derive(serde::Deserialize)]
struct Cancel {
    #[serde(rename = "providerAccountId")]
    provider: String,
}
async fn cancel(
    State(login): State<Arc<AccountLogin>>,
    Extension(state): Extension<ChatState>,
    a: Authenticated,
    Path((id, appointment)): Path<(String, String)>,
    req: Result<Json<Cancel>, JsonRejection>,
) -> Result<(), StatusCode> {
    let Json(req) = req.map_err(|_| StatusCode::BAD_REQUEST)?;
    let actor = actor(&a).await?;
    let change = appointments::cancel(&a.db, actor, &id, &req.provider, &appointment).await?;
    notify_case(
        &login,
        state,
        &a,
        actor,
        &change,
        Some(&format!("cancel:{appointment}")),
    )
    .await
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Range {
    #[serde(rename = "userId")]
    _user_id: String,
    range_start: String,
    range_end: String,
}
async fn calendar(a: Authenticated, Query(q): Query<Range>) -> Result<Json<Value>, StatusCode> {
    appointments::agenda(&a.db, actor(&a).await?, &q.range_start, &q.range_end)
        .await
        .map(Json)
}
