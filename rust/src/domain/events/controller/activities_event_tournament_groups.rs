use crate::domain::events::{
    dto::event_leaderboard_dtos::{EventTournamentGroup, EventTournamentGroupsState},
    service::activities_event_leaderboard::{query_stage_groups, query_tournament_groups},
};
use axum::{Json, Router, extract::Query, http::StatusCode, routing::get};
use myscoutee_base::domain::accounts::{AccountLogin, auth::Authenticated};
use serde::Deserialize;
use std::sync::Arc;
pub(super) fn routes() -> Router<Arc<AccountLogin>> {
    Router::new()
        .route(
            "/activities/events/tournament-groups/group",
            post(save_group),
        )
        .route(
            "/activities/events/tournament-groups/group/delete",
            post(delete_group),
        )
        .route("/activities/events/tournament-groups", get(groups))
        .route(
            "/activities/events/tournament-groups/stage-groups",
            get(stage_groups),
        )
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GroupQuery {
    event_id: String,
    user_id: String,
}
async fn groups(
    a: Authenticated,
    Query(q): Query<GroupQuery>,
) -> Result<Json<EventTournamentGroupsState>, StatusCode> {
    let actor = a
        .principal
        .user
        .as_ref()
        .and_then(|u| u.get_str("userId").ok())
        .ok_or(StatusCode::UNAUTHORIZED)?;
    query_tournament_groups(&a.db, q.event_id.trim(), actor, q.user_id.trim())
        .await
        .map(Json)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StageQuery {
    event_id: String,
    slot_id: Option<String>,
    stage_id: String,
    user_id: Option<String>,
}
async fn stage_groups(
    a: Authenticated,
    Query(q): Query<StageQuery>,
) -> Result<Json<Vec<EventTournamentGroup>>, StatusCode> {
    query_stage_groups(
        &a.db,
        q.event_id.trim(),
        q.slot_id.as_deref().unwrap_or_default().trim(),
        q.stage_id.trim(),
        q.user_id.as_deref().unwrap_or_default().trim(),
    )
    .await
    .map(Json)
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}

use crate::domain::events::{
    dto::event_leaderboard_dtos::{
        EventTournamentGroupDeleteRequest, EventTournamentGroupUpsertRequest,
    },
    service::activities_event_leaderboard::change_tournament_group,
};
use axum::{extract::rejection::JsonRejection, routing::post};
async fn save_group(
    a: Authenticated,
    body: Result<Json<EventTournamentGroupUpsertRequest>, JsonRejection>,
) -> Result<Json<EventTournamentGroupsState>, StatusCode> {
    let req = body.map_err(|_| StatusCode::BAD_REQUEST)?.0;
    edit_group(a, req, false).await
}
async fn delete_group(
    a: Authenticated,
    body: Result<Json<EventTournamentGroupDeleteRequest>, JsonRejection>,
) -> Result<Json<EventTournamentGroupsState>, StatusCode> {
    let d = body.map_err(|_| StatusCode::BAD_REQUEST)?.0;
    edit_group(
        a,
        EventTournamentGroupUpsertRequest {
            event_id: d.event_id,
            slot_id: d.slot_id,
            sub_event_id: d.sub_event_id,
            group_id: d.group_id,
            actor_user_id: d.actor_user_id,
            ..Default::default()
        },
        true,
    )
    .await
}
async fn edit_group(
    a: Authenticated,
    req: EventTournamentGroupUpsertRequest,
    remove: bool,
) -> Result<Json<EventTournamentGroupsState>, StatusCode> {
    let actor = a
        .principal
        .user
        .as_ref()
        .and_then(|u| u.get_str("userId").ok())
        .ok_or(StatusCode::UNAUTHORIZED)?;
    change_tournament_group(&a.db, actor, &req, remove)
        .await
        .map(Json)
}
