use super::super::{
    dto::auth_dtos::{UserFeedbackSubmitRequest, UserReportUserSubmitRequest},
    service::moderation_submission,
};
use axum::{Extension, http::HeaderMap};
use axum::{
    Json, Router,
    extract::{State, rejection::JsonRejection},
    http::StatusCode,
    routing::post,
};
use myscoutee_base::{
    common::bootstrap::header,
    domain::{
        accounts::{AccountLogin, auth::Authenticated},
        localization::Cache,
    },
};
use serde_json::Value;
use std::sync::Arc;

pub(super) fn routes(labels: [Cache; 2]) -> Router<Arc<AccountLogin>> {
    Router::new()
        .route("/auth/me/feedback", post(feedback))
        .route("/auth/me/report-user", post(report))
        .layer(Extension(labels))
}

fn response(mut value: Value, messages: &Cache, headers: &HeaderMap) -> Json<Value> {
    if let Some(key) = value["message"].as_str() {
        value["message"] = serde_json::json!(
            messages
                .snapshot()
                .request_message(header(headers, "accept-language"), key)
        );
    }
    Json(value)
}

async fn feedback(
    State(login): State<Arc<AccountLogin>>,
    a: Authenticated,
    Extension(labels): Extension<[Cache; 2]>,
    headers: HeaderMap,
    body: Result<Json<UserFeedbackSubmitRequest>, JsonRejection>,
) -> Result<Json<Value>, StatusCode> {
    let Json(request) = body.map_err(|_| StatusCode::BAD_REQUEST)?;
    moderation_submission::feedback(&login, &a, request)
        .await
        .map(|value| response(value, &labels[usize::from(a.demo)], &headers))
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}

async fn report(
    State(login): State<Arc<AccountLogin>>,
    a: Authenticated,
    Extension(labels): Extension<[Cache; 2]>,
    headers: HeaderMap,
    body: Result<Json<UserReportUserSubmitRequest>, JsonRejection>,
) -> Result<Json<Value>, StatusCode> {
    let Json(request) = body.map_err(|_| StatusCode::BAD_REQUEST)?;
    moderation_submission::report(&login, &a, request)
        .await
        .map(|value| response(value, &labels[usize::from(a.demo)], &headers))
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}
