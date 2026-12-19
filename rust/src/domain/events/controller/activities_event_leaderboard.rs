use crate::domain::events::{
    dto::event_leaderboard_dtos::{EventLeaderboardEntryUpsertRequest, EventLeaderboardState},
    service::activities_event_leaderboard::{leaderboard, upsert_entry},
};
use axum::{
    Json, Router,
    extract::{Query, rejection::JsonRejection},
    http::StatusCode,
    routing::{get, post},
};
use myscoutee_base::domain::accounts::{AccountLogin, auth::Authenticated};
use serde::Deserialize;
use std::sync::Arc;
pub(super) fn routes() -> Router<Arc<AccountLogin>> {
    Router::new()
        .route("/activities/events/leaderboard", get(state))
        .route("/activities/events/leaderboard/entry", post(entry))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LeaderboardQuery {
    event_id: String,
    sub_event_id: String,
}
async fn state(
    a: Authenticated,
    Query(q): Query<LeaderboardQuery>,
) -> Result<Json<EventLeaderboardState>, StatusCode> {
    let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    leaderboard(&a.db, user, q.event_id.trim(), q.sub_event_id.trim())
        .await
        .map(Json)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}
async fn entry(
    a: Authenticated,
    body: Result<Json<EventLeaderboardEntryUpsertRequest>, JsonRejection>,
) -> Result<Json<EventLeaderboardState>, StatusCode> {
    let req = body.map_err(|_| StatusCode::BAD_REQUEST)?.0;
    let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    upsert_entry(&a.db, user, &req).await.map(Json)
}
