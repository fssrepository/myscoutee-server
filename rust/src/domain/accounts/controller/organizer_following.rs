use super::super::service::organizer_following;
use axum::{
    Json, Router,
    extract::{Query, rejection::JsonRejection},
    http::StatusCode,
    routing::{get, post},
};
use myscoutee_base::domain::accounts::{AccountLogin, auth::Authenticated};
use serde::Deserialize;
use serde_json::Value;
use std::sync::Arc;

pub(super) fn routes() -> Router<Arc<AccountLogin>> {
    Router::new()
        .route("/activities/events/following", post(change))
        .route("/activities/events/following/members", get(members))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FollowRequest {
    organizer_id: Option<String>,
    followed: Option<bool>,
}
#[derive(Deserialize)]
struct Viewer {
    #[serde(rename = "userId")]
    _user_id: String,
}

async fn change(
    a: Authenticated,
    body: Result<Json<FollowRequest>, JsonRejection>,
) -> Result<Json<Value>, StatusCode> {
    let Json(req) = body.map_err(|_| StatusCode::BAD_REQUEST)?;
    let uid = a
        .principal
        .user
        .as_ref()
        .and_then(|u| u.get_str("userId").ok())
        .filter(|id| !id.is_empty())
        .ok_or(StatusCode::UNAUTHORIZED)?;
    organizer_following::change(
        &a.db,
        uid,
        req.organizer_id.as_deref().unwrap_or_default(),
        req.followed.unwrap_or(false),
    )
    .await
    .map(Json)
}

async fn members(a: Authenticated, Query(_): Query<Viewer>) -> Result<Json<Value>, StatusCode> {
    let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    organizer_following::members(&a.db, user).await.map(Json)
}
