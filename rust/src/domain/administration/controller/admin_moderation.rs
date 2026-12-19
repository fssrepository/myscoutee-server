use crate::domain::{
    administration::service::administrative_actor, content::service::admin_moderation,
};
use axum::{
    Json, Router,
    extract::State,
    http::{StatusCode, Uri},
    routing::get,
};
use myscoutee_base::domain::accounts::{AccountLogin, auth::Authenticated, query};
use serde_json::Value;
use std::sync::Arc;

use crate::domain::{
    administration::dto::admin_dtos::AdminActionRequest,
    content::service::admin_moderation_actions::{Action, ModerationActions},
};
use axum::{Extension, body::Bytes, extract::Path, routing::post};
use myscoutee_base::domain::{
    accounts::service::profile_status_work::StatusObserver, chat::controller::chats::ChatState,
};

pub fn routes(login: Arc<AccountLogin>, chats: ChatState, observer: StatusObserver) -> Router {
    Router::new()
        .route("/admin/dashboard", get(dashboard))
        .route(
            "/admin/users/{id}/warn",
            post(change).layer(Extension(Action::Warn)),
        )
        .route(
            "/admin/users/{id}/block",
            post(change).layer(Extension(Action::Block)),
        )
        .route(
            "/admin/users/{id}/unblock",
            post(change).layer(Extension(Action::Unblock)),
        )
        .route(
            "/admin/reports/{id}/resolve",
            post(change).layer(Extension(Action::Report)),
        )
        .route(
            "/admin/feedback/{id}/resolve",
            post(change).layer(Extension(Action::Feedback)),
        )
        .layer(Extension(chats))
        .layer(Extension(observer))
        .with_state(login)
}

async fn dashboard(
    State(login): State<Arc<AccountLogin>>,
    a: Authenticated,
    uri: Uri,
) -> Result<Json<Value>, StatusCode> {
    let selected = query(&uri, "adminUserId").unwrap_or_default();
    let actor = administrative_actor::resolve(&login, &a, &selected).await?;
    let reports = query(&uri, "reportsStatus").unwrap_or_default();
    let feedback = query(&uri, "feedbackStatus").unwrap_or_default();
    admin_moderation::dashboard(&a.db, &actor, &reports, &feedback)
        .await
        .map(Json)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}

async fn change(
    State(login): State<Arc<AccountLogin>>,
    a: Authenticated,
    Extension(action): Extension<Action>,
    Extension(chats): Extension<ChatState>,
    Extension(observer): Extension<StatusObserver>,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Json<Value>, StatusCode> {
    let input = if body.is_empty() {
        AdminActionRequest::default()
    } else {
        serde_json::from_slice::<Option<AdminActionRequest>>(&body)
            .map_err(|_| StatusCode::BAD_REQUEST)?
            .unwrap_or_default()
    };
    let selected = input.admin_user_id.as_deref().unwrap_or_default();
    let actor = administrative_actor::resolve(&login, &a, selected).await?;
    ModerationActions {
        login: &login,
        session: &a,
        actor: &actor,
        chats: &chats,
        observer: &observer,
    }
    .apply(action, &id, input)
    .await?;
    admin_moderation::dashboard(&a.db, &actor, "", "")
        .await
        .map(Json)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}
