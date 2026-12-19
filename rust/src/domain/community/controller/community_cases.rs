use super::super::service::community_case_actions;
use super::super::service::community_case_save::{self, Change};
use super::super::service::community_scheduled_tasks as tasks;
use super::super::service::{community_access, community_cases};
use crate::domain::email::service::scheduled_message_task::schedule_case_feedback;
use crate::domain::{chat::service::resource_conversation, groups::api::base_groups::BASE_IDS};
use axum::{Extension, extract::State};
use axum::{
    Json, Router,
    extract::{Path, Query, rejection::JsonRejection},
    http::StatusCode,
    routing::{get, post},
};
use myscoutee_base::domain::accounts::{AccountLogin, auth::Authenticated};
use myscoutee_base::domain::chat::controller::chats::{ChatState, chats};
use serde::Deserialize;
use serde_json::Value;
use std::sync::Arc;

pub fn routes(login: Arc<AccountLogin>, state: ChatState) -> Router {
    Router::new()
        .route(
            "/operator/community/providers",
            get(super::operator_community::providers),
        )
        .route("/community-cases", get(page).post(save))
        .route("/community-cases/tasks", get(tasks_page).post(save_task))
        .route("/community-cases/tasks/{id}/action", post(task_action))
        .route("/community-cases/{id}", get(detail))
        .route("/community-cases/{id}/read", post(read))
        .route("/community-cases/{id}/action", post(action))
        .merge(super::service_offerings::routes())
        .merge(super::case_appointments::routes())
        .merge(super::community_announcements::routes())
        .layer(Extension(state))
        .with_state(login)
}
#[derive(Deserialize)]
pub(super) struct Identity {
    #[serde(rename = "userId")]
    _user_id: String,
}
#[derive(Deserialize)]
struct Read {
    #[serde(rename = "version")]
    _version: Option<i64>,
}

pub(super) async fn actor(a: &Authenticated) -> Result<&str, StatusCode> {
    community_access::actor(
        &a.db,
        a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?,
    )
    .await
}
async fn page(
    a: Authenticated,
    Query(q): Query<community_cases::Query>,
) -> Result<Json<Value>, StatusCode> {
    community_cases::page(&a.db, actor(&a).await?, q)
        .await
        .map(Json)
}
async fn detail(
    a: Authenticated,
    Path(id): Path<String>,
    _: Query<Identity>,
) -> Result<Json<Value>, StatusCode> {
    community_cases::detail(&a.db, actor(&a).await?, &id, false)
        .await
        .map(Json)
}
async fn read(
    a: Authenticated,
    Path(id): Path<String>,
    req: Result<Json<Read>, JsonRejection>,
) -> Result<Json<Value>, StatusCode> {
    let _ = req.map_err(|_| StatusCode::BAD_REQUEST)?;
    community_cases::detail(&a.db, actor(&a).await?, &id, true)
        .await
        .map(Json)
}

async fn save(
    State(login): State<Arc<AccountLogin>>,
    Extension(state): Extension<ChatState>,
    a: Authenticated,
    req: Result<Json<community_case_save::SaveCase>, JsonRejection>,
) -> Result<Json<Value>, StatusCode> {
    let Json(req) = req.map_err(|_| StatusCode::BAD_REQUEST)?;
    let actor = actor(&a).await?;
    let change = community_case_save::save(&a.db, actor, req).await?;
    finish_case(&login, state, &a, actor, change).await
}
async fn action(
    State(login): State<Arc<AccountLogin>>,
    Extension(state): Extension<ChatState>,
    a: Authenticated,
    req_id: Path<String>,
    req: Result<Json<super::super::dto::case_details::Command>, JsonRejection>,
) -> Result<Json<Value>, StatusCode> {
    let Json(req) = req.map_err(|_| StatusCode::BAD_REQUEST)?;
    let actor = actor(&a).await?;
    let change = community_case_actions::apply(&a.db, actor, &req_id.0, req).await?;
    finish_case(&login, state, &a, actor, change).await
}
async fn finish_case(
    login: &AccountLogin,
    state: ChatState,
    a: &Authenticated,
    actor: &str,
    change: Change,
) -> Result<Json<Value>, StatusCode> {
    notify_case(login, state, a, actor, &change, None).await?;
    community_cases::detail_item(&a.db, actor, change.record)
        .await
        .map(Json)
}

async fn tasks_page(
    a: Authenticated,
    Query(q): Query<community_cases::Query>,
) -> Result<Json<Value>, StatusCode> {
    tasks::page(&a.db, actor(&a).await?, q).await.map(Json)
}
async fn save_task(
    a: Authenticated,
    request: Result<Json<tasks::SaveTask>, JsonRejection>,
) -> Result<Json<Value>, StatusCode> {
    let Json(req) = request.map_err(|_| StatusCode::BAD_REQUEST)?;
    tasks::save(&a.db, actor(&a).await?, req).await.map(Json)
}
#[derive(Deserialize)]
struct TaskCommand {
    action: Option<String>,
    #[serde(rename = "version")]
    _version: Option<i64>,
}
async fn task_action(
    a: Authenticated,
    Path(id): Path<String>,
    request: Result<Json<TaskCommand>, JsonRejection>,
) -> Result<Json<Value>, StatusCode> {
    let Json(req) = request.map_err(|_| StatusCode::BAD_REQUEST)?;
    tasks::action(
        &a.db,
        actor(&a).await?,
        &id,
        req.action.as_deref().unwrap_or_default(),
    )
    .await
    .map(Json)
}

pub(super) async fn notify_case(
    login: &AccountLogin,
    state: ChatState,
    a: &Authenticated,
    actor: &str,
    change: &Change,
    occurrence: Option<&str>,
) -> Result<(), StatusCode> {
    publish_case(
        &chats(a, state)?,
        login.roles(a.demo).outbox,
        actor,
        change,
        occurrence,
    )
    .await
}

pub(crate) async fn publish_case(
    chats: &myscoutee_base::domain::chat::service::chat::Chats<'_>,
    mut outbox: myscoutee_base::domain::notifications::Outbox<'_>,
    actor: &str,
    change: &Change,
    occurrence: Option<&str>,
) -> Result<(), StatusCode> {
    if change.action == "complete" {
        let (key, snapshot) = change.snapshot();
        schedule_case_feedback(chats.db, BASE_IDS[1], &key, snapshot)
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    }
    if !change.action.is_empty() {
        resource_conversation::sync_case(chats, &change.id(), &change.record).await?;
        outbox.group = Some(BASE_IDS[1]);
        change
            .notify_for(chats.db, actor, &outbox, occurrence)
            .await?;
    }
    Ok(())
}
