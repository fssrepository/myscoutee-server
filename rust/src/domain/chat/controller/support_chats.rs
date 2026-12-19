use crate::domain::chat::service::support_conversation;
use axum::{
    Extension, Router,
    extract::{Json, Path, Query, rejection::JsonRejection},
    http::StatusCode,
    routing::post,
};
use myscoutee_base::domain::{
    accounts::{AccountLogin, auth::Authenticated},
    chat::controller::chats::{ChatState, chats},
};
use serde::Deserialize;
use serde_json::Value;
use std::sync::Arc;
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Request {
    user_id: Option<String>,
    action: String,
}
pub fn routes(login: Arc<AccountLogin>, state: ChatState) -> Router {
    Router::new()
        .route("/activities/chats/{chatId}/support-case", post(update))
        .layer(Extension(state))
        .with_state(login)
}
async fn update(
    a: Authenticated,
    Extension(state): Extension<ChatState>,
    Path(id): Path<String>,
    Query(q): Query<Request>,
    body: Result<Json<Request>, JsonRejection>,
) -> Result<Json<Value>, StatusCode> {
    let Json(req) = body.map_err(|_| StatusCode::BAD_REQUEST)?;
    let subject = req.user_id.or(q.user_id).unwrap_or_default();
    support_conversation::update(&chats(&a, state)?, &id, &subject, &req.action)
        .await
        .map(Json)
}
