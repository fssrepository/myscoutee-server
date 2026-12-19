use super::super::{dto::share_token_dtos::ShareTokenCreateRequest, service::share_tokens};
use axum::{
    Json, Router,
    extract::rejection::JsonRejection,
    http::{StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use myscoutee_base::domain::accounts::{AccountLogin, auth::Authenticated, query};
use serde_json::{Value, json};
use std::sync::Arc;

pub fn routes(login: Arc<AccountLogin>) -> Router {
    Router::new()
        .route("/share-tokens", post(create))
        .route("/share-tokens/resolve", get(resolve))
        .with_state(login)
}
async fn create(
    a: Authenticated,
    body: Result<Json<ShareTokenCreateRequest>, JsonRejection>,
) -> Result<Json<Value>, StatusCode> {
    let Json(request) = body.map_err(|_| StatusCode::BAD_REQUEST)?;
    let token = share_tokens::create(&a.db, request)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(Json(json!({"token":token})))
}
async fn resolve(a: Authenticated, uri: Uri) -> Result<Response, StatusCode> {
    let token = query(&uri, "token").ok_or(StatusCode::BAD_REQUEST)?;
    let result = share_tokens::resolve(&a.db, &token)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(match result {
        Some(value) => Json(value).into_response(),
        None => StatusCode::OK.into_response(),
    })
}
