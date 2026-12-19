use super::super::{
    dto::content_moderation_dtos::{Decision, Reviewer, SaveSettings},
    service::content_moderation as moderation,
};
use crate::domain::{
    accounts::repository::community_group_profiles::workspace,
    administration::service::administrative_actor,
    groups::{
        api::base_groups::BASE_IDS,
        mapper::community_group_mapper::{bucket, text},
    },
};
use axum::{
    Extension, Json, Router,
    extract::{Path, Query, State, rejection::JsonRejection},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use myscoutee_base::domain::{
    accounts::{AccountLogin, auth::Authenticated},
    chat::controller::chats::ChatState,
};
use serde::Deserialize;
use serde_json::Value;
use std::sync::Arc;
type Output = Result<Json<Value>, StatusCode>;
const BAD: StatusCode = StatusCode::BAD_REQUEST;

pub fn routes(login: Arc<AccountLogin>, chats: ChatState) -> Router {
    let mut router = Router::new();
    for prefix in [
        "/admin/content-moderation",
        "/groups/{groupId}/content-moderation",
    ] {
        router = router
            .route(prefix, get(page))
            .route(&format!("{prefix}/state"), get(state))
            .route(&format!("{prefix}/settings"), post(settings))
            .route(&format!("{prefix}/{{id}}/decision"), post(decide))
            .route(&format!("{prefix}/{{id}}/detail"), get(detail));
    }
    router.layer(Extension(chats)).with_state(login)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Scope {
    group_id: Option<String>,
    id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AdminQuery {
    admin_user_id: String,
    category: Option<String>,
    status: Option<String>,
    cursor: Option<String>,
    page_size: Option<String>,
}

async fn actor(
    login: &AccountLogin,
    a: &Authenticated,
    requested: &str,
    group: Option<&str>,
) -> Result<Reviewer, StatusCode> {
    if group.is_none()
        || group.is_some_and(|id| BASE_IDS.contains(&id)) && (a.principal.admin || a.demo)
    {
        match administrative_actor::resolve(login, a, requested).await {
            Ok(admin)
                if group.is_none()
                    || admin
                        .group
                        .as_deref()
                        .is_some_and(|g| BASE_IDS.contains(&g)) =>
            {
                let u = admin.user;
                return Ok(Reviewer {
                    id: u.id,
                    name: u.name,
                    initials: u.initials,
                });
            }
            Err(e) if group.is_none() || e == StatusCode::SERVICE_UNAVAILABLE => return Err(e),
            _ => {}
        }
    }
    let uid = a.selected_id().ok_or(StatusCode::UNAUTHORIZED)?;
    let (g, m, profile) = workspace(&a.db, uid, group.ok_or(StatusCode::FORBIDDEN)?).await?;
    if text(&g, "lifecycleStatus") == "under-review"
        || bucket(&m) != "hosting"
        || text(&profile, "userId").is_empty()
    {
        return Err(StatusCode::FORBIDDEN);
    }
    Ok(Reviewer {
        id: text(&profile, "userId").into(),
        name: text(&profile, "name").into(),
        initials: text(&profile, "initials").into(),
    })
}
async fn page(
    State(login): State<Arc<AccountLogin>>,
    a: Authenticated,
    Path(s): Path<Scope>,
    Query(q): Query<AdminQuery>,
) -> Output {
    let group = s.group_id.as_deref();
    actor(&login, &a, &q.admin_user_id, group).await?;
    let category = q
        .category
        .as_deref()
        .filter(|v| !v.is_empty())
        .unwrap_or("all");
    let status = q
        .status
        .as_deref()
        .filter(|v| !v.is_empty())
        .unwrap_or("under-review");
    let size = q
        .page_size
        .as_deref()
        .filter(|v| !v.is_empty())
        .unwrap_or("10")
        .parse()
        .map_err(|_| BAD)?;
    moderation::page(&a.db, group, category, status, q.cursor.as_deref(), size)
        .await
        .map(Json)
}
async fn state(
    State(login): State<Arc<AccountLogin>>,
    a: Authenticated,
    Path(s): Path<Scope>,
    Query(q): Query<AdminQuery>,
) -> Output {
    let group = s.group_id.as_deref();
    actor(&login, &a, &q.admin_user_id, group).await?;
    moderation::snapshot(&a.db, group)
        .await
        .map(Json)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}
async fn detail(
    State(login): State<Arc<AccountLogin>>,
    a: Authenticated,
    Path(s): Path<Scope>,
    Query(q): Query<AdminQuery>,
) -> Result<Response, StatusCode> {
    let group = s.group_id.as_deref();
    actor(&login, &a, &q.admin_user_id, group).await?;
    let value = moderation::detail(&a.db, group, s.id.as_deref().ok_or(BAD)?).await?;
    Ok(if value.is_null() {
        StatusCode::OK.into_response()
    } else {
        Json(value).into_response()
    })
}
async fn settings(
    State(login): State<Arc<AccountLogin>>,
    a: Authenticated,
    Path(s): Path<Scope>,
    body: Result<Json<SaveSettings>, JsonRejection>,
) -> Output {
    let group = s.group_id.as_deref();
    let Json(q) = body.map_err(|_| BAD)?;
    actor(&login, &a, &q.admin_user_id, group).await?;
    moderation::save_settings(&a.db, group, q).await.map(Json)
}
async fn decide(
    State(login): State<Arc<AccountLogin>>,
    Extension(chats): Extension<ChatState>,
    a: Authenticated,
    Path(s): Path<Scope>,
    body: Result<Json<Decision>, JsonRejection>,
) -> Output {
    let group = s.group_id.as_deref();
    let Json(q) = body.map_err(|_| BAD)?;
    let user = actor(&login, &a, &q.admin_user_id, group).await?;
    moderation::Review {
        db: &a.db,
        chats: &chats,
        redis: &a.redis,
        demo: a.demo,
    }
    .decide(group, s.id.as_deref().ok_or(BAD)?, q, user)
    .await
    .map(Json)
}
