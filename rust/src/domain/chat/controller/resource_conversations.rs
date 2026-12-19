use crate::domain::chat::{dto::chat_dtos::ServiceRequest, service::resource_conversation};
use axum::{
    Extension, Router,
    extract::{Json, rejection::JsonRejection},
    http::StatusCode,
    routing::post,
};
use myscoutee_base::domain::{
    accounts::{AccountLogin, auth::Authenticated},
    chat::controller::chats::{ChatState, chats},
};
use serde_json::Value;
use std::sync::Arc;

pub fn routes(login: Arc<AccountLogin>, state: ChatState) -> Router {
    Router::new()
        .route("/activities/chats/service", post(ensure))
        .layer(Extension(state))
        .with_state(login)
}
async fn ensure(
    a: Authenticated,
    Extension(state): Extension<ChatState>,
    body: Result<Json<ServiceRequest>, JsonRejection>,
) -> Result<Json<Value>, StatusCode> {
    let Json(req) = body.map_err(|_| StatusCode::BAD_REQUEST)?;
    resource_conversation::ensure(&chats(&a, state)?, req)
        .await
        .map(Json)
}
