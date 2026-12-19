use crate::domain::chat::service::chat;
use axum::{
    Extension, Router,
    extract::{Json, Path, Query, rejection::JsonRejection},
    http::StatusCode,
    routing::{get, post},
};
use myscoutee_base::domain::{
    accounts::{AccountLogin, auth::Authenticated},
    chat::controller::chats::{ChatState, chats},
};
use serde::Deserialize;
use serde_json::Value;
use std::sync::Arc;

#[derive(Deserialize)]
struct Shared {
    #[serde(rename = "userId")]
    _user_id: String,
    kind: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Members {
    user_ids: Option<Vec<String>>,
}
pub fn routes(login: Arc<AccountLogin>, state: ChatState) -> Router {
    Router::new()
        .route("/activities/chats/{chatId}/shared-messages", get(shared))
        .route("/activities/chats/{chatId}/members", post(add_members))
        .layer(Extension(state))
        .with_state(login)
}
async fn shared(
    a: Authenticated,
    Extension(state): Extension<ChatState>,
    Path(id): Path<String>,
    Query(q): Query<Shared>,
) -> Result<Json<Value>, StatusCode> {
    chat::shared_messages(&chats(&a, state)?, &id, &q.kind)
        .await
        .map(Json)
}
async fn add_members(
    a: Authenticated,
    Extension(state): Extension<ChatState>,
    Path(id): Path<String>,
    body: Result<Json<Members>, JsonRejection>,
) -> Result<Json<Value>, StatusCode> {
    let Json(req) = body.map_err(|_| StatusCode::BAD_REQUEST)?;
    chat::add_contact_chat_members(
        &chats(&a, state)?,
        &id,
        req.user_ids.as_deref().unwrap_or_default(),
    )
    .await
    .map(Json)
}
