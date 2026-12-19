use super::super::service::community_provider;
use axum::{Json, http::StatusCode};
use myscoutee_base::domain::accounts::auth::Operator;
use serde_json::Value;

pub(super) async fn providers(Operator(a): Operator) -> Result<Json<Value>, StatusCode> {
    community_provider::available(&a.db).await.map(Json)
}
