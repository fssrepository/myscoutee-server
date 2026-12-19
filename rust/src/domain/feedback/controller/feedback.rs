use super::super::service::feedback_evaluation;
use super::super::service::feedback_page;
use super::super::service::{feedback, feedback_detail, feedback_received, feedback_submit};
use axum::{
    Json, Router,
    extract::{MatchedPath, Query, rejection::JsonRejection},
    http::StatusCode,
    routing::{get, post},
};
use myscoutee_base::domain::accounts::{AccountLogin, auth::Authenticated};
use serde::Deserialize;
use serde_json::Value;
use std::sync::Arc;

pub fn routes(login: Arc<AccountLogin>) -> Router {
    Router::new()
        .route("/feedback", get(states))
        .route("/feedback/page", post(page))
        .route(
            "/feedback/evaluations/stats/{provider}",
            get(evaluation_stats),
        )
        .route("/feedback/evaluations/{id}", post(evaluation_action))
        .route("/feedback/submit", post(submit))
        .route("/feedback/detail", post(detail))
        .route("/feedback/stat", post(detail))
        .route("/feedback/received", get(states))
        .route("/feedback/note", post(change))
        .route("/feedback/remove", post(change))
        .route("/feedback/restore", post(change))
        .with_state(login)
}

#[derive(Deserialize)]
struct Viewer {
    #[serde(rename = "userId")]
    _user_id: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Change {
    user_id: Option<String>,
    event_id: Option<String>,
    text: Option<String>,
}

async fn states(
    a: Authenticated,
    path: MatchedPath,
    Query(_): Query<Viewer>,
) -> Result<Json<Value>, StatusCode> {
    let user = a
        .principal
        .user
        .as_ref()
        .and_then(|u| u.get_str("userId").ok())
        .filter(|s| !s.is_empty())
        .ok_or(StatusCode::UNAUTHORIZED)?;
    if path.as_str() == "/feedback/received" {
        feedback_received::received(&a.db, user).await
    } else {
        feedback::query_states(&a.db, user).await
    }
    .map(Json)
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}

async fn change(
    a: Authenticated,
    path: MatchedPath,
    req: Result<Json<Change>, JsonRejection>,
) -> Result<(), StatusCode> {
    let Json(req) = req.map_err(|_| StatusCode::BAD_REQUEST)?;
    let profile = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    let user = profile
        .get_str("userId")
        .ok()
        .filter(|s| !s.is_empty())
        .ok_or(StatusCode::UNAUTHORIZED)?;
    if req
        .user_id
        .as_deref()
        .map(str::trim)
        .is_some_and(|s| !s.is_empty() && s != user)
    {
        return Err(StatusCode::FORBIDDEN);
    }
    feedback::change_state(
        &a.db,
        profile,
        path.as_str().trim_start_matches("/feedback/"),
        req.event_id.as_deref().unwrap_or_default().trim(),
        req.text.as_deref().unwrap_or_default().trim(),
    )
    .await
}
#[derive(Deserialize)]
struct Detail {
    #[serde(rename = "eventId")]
    event_id: Option<String>,
}
async fn detail(
    path: MatchedPath,
    a: Authenticated,
    req: Result<Json<Detail>, JsonRejection>,
) -> Result<Json<Value>, StatusCode> {
    let Json(req) = req.map_err(|_| StatusCode::BAD_REQUEST)?;
    let profile = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    let id = req.event_id.as_deref().unwrap_or_default().trim();
    if path.as_str() == "/feedback/stat" {
        feedback_received::stat(&a.db, profile, id).await
    } else {
        feedback_detail::detail(&a.db, profile, id).await
    }
    .map(Json)
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}
async fn submit(
    axum::extract::State(login): axum::extract::State<Arc<AccountLogin>>,
    a: Authenticated,
    req: Result<Json<feedback_submit::Submission>, JsonRejection>,
) -> Result<Json<Value>, StatusCode> {
    use myscoutee_base::domain::administration::{AdminTelemetryEvent, service::admin_telemetry};
    let Json(req) = req.map_err(|_| StatusCode::BAD_REQUEST)?;
    let profile = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    let actor = profile
        .get_str("userId")
        .map_err(|_| StatusCode::UNAUTHORIZED)?;
    let id = req.feedback.event_id.trim();
    feedback_submit::submit(&a.db, profile, &req, &login.roles(a.demo).outbox).await?;
    admin_telemetry::record(
        &a.redis,
        a.demo,
        None,
        AdminTelemetryEvent {
            event_key: "feedback.submitted".into(),
            domain: "events".into(),
            entity_id: id.into(),
            actor_user_id: actor.into(),
            ..Default::default()
        },
    )
    .await;
    feedback_detail::detail(&a.db, profile, id)
        .await
        .map(Json)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}
async fn evaluation_action(
    axum::extract::State(login): axum::extract::State<Arc<AccountLogin>>,
    a: Authenticated,
    axum::extract::Path(id): axum::extract::Path<String>,
    req: Result<Json<feedback_evaluation::Command>, JsonRejection>,
) -> Result<(), StatusCode> {
    let Json(cmd) = req.map_err(|_| StatusCode::BAD_REQUEST)?;
    let profile = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    let actor = crate::domain::community::service::community_access::actor(&a.db, profile).await?;
    let mut outbox = login.roles(a.demo).outbox;
    outbox.group = Some(crate::domain::groups::api::base_groups::BASE_IDS[1]);
    feedback_evaluation::action(&a.db, actor, &id, cmd, &outbox).await
}
async fn evaluation_stats(
    a: Authenticated,
    axum::extract::Path(provider): axum::extract::Path<String>,
    Query(_): Query<Viewer>,
) -> Result<Json<Value>, StatusCode> {
    let profile = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    crate::domain::community::service::community_access::actor(&a.db, profile).await?;
    feedback_evaluation::stats(&a.db, &provider)
        .await
        .map(Json)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}
async fn page(
    a: Authenticated,
    req: Result<Json<feedback_page::PageQuery>, JsonRejection>,
) -> Result<Json<Value>, StatusCode> {
    let Json(req) = req.map_err(|_| StatusCode::BAD_REQUEST)?;
    let profile = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    feedback_page::page(&a.db, profile, req).await.map(Json)
}
