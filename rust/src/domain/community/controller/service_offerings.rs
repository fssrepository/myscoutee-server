use super::super::service::service_offerings::{self, Query as OfferingQuery};
use super::community_cases::{Identity, actor};
use axum::{
    Json, Router,
    extract::{Path, Query},
    http::StatusCode,
    routing::get,
};
use myscoutee_base::domain::accounts::{AccountLogin, auth::Authenticated};
use serde_json::Value;
use std::sync::Arc;
pub(super) fn routes() -> Router<Arc<AccountLogin>> {
    Router::new()
        .route("/service-offerings", get(page).post(save))
        .route(
            "/service-offerings/{id}/action",
            axum::routing::post(action),
        )
        .route("/service-offerings/{id}", get(detail))
}

async fn detail(
    a: Authenticated,
    Path(id): Path<String>,
    _: Query<Identity>,
) -> Result<Json<Value>, StatusCode> {
    service_offerings::detail(&a.db, actor(&a).await?, &id)
        .await
        .map(Json)
}
async fn page(
    a: Authenticated,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Result<Json<Value>, StatusCode> {
    let get = |key: &str| {
        pairs
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    };
    if get("userId").is_none() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let mut ids = pairs
        .iter()
        .filter(|(k, _)| k == "serviceIds")
        .map(|(_, v)| v.clone())
        .collect::<Vec<_>>();
    if ids.len() == 1 {
        ids = ids[0].split(',').map(|s| s.trim().to_owned()).collect();
    }
    let q = OfferingQuery {
        scope: get("scope")
            .filter(|s| !s.is_empty())
            .unwrap_or("own")
            .into(),
        status: get("status")
            .filter(|s| !s.is_empty())
            .unwrap_or("published")
            .into(),
        category: get("category").unwrap_or_default().into(),
        search: get("search").unwrap_or_default().into(),
        max_distance_km: get("maxDistanceKm")
            .filter(|s| !s.is_empty())
            .map(str::parse)
            .transpose()
            .map_err(|_| StatusCode::BAD_REQUEST)?,
        ids: (!ids.is_empty()).then_some(ids),
        cursor: get("cursor").map(str::to_owned),
        size: get("pageSize").map(str::to_owned),
    };
    service_offerings::page(&a.db, actor(&a).await?, q)
        .await
        .map(Json)
}

use super::super::dto::service_offering::ServiceOffering;
use axum::extract::rejection::JsonRejection;

async fn save(
    a: Authenticated,
    req: Result<Json<ServiceOffering>, JsonRejection>,
) -> Result<Json<Value>, StatusCode> {
    let Json(req) = req.map_err(|_| StatusCode::BAD_REQUEST)?;
    service_offerings::save(&a.db, actor(&a).await?, req)
        .await
        .map(Json)
}
#[derive(serde::Deserialize)]
struct Command {
    action: Option<String>,
    #[serde(rename = "version")]
    _version: Option<i64>,
}
async fn action(
    a: Authenticated,
    Path(id): Path<String>,
    req: Result<Json<Command>, JsonRejection>,
) -> Result<Json<Value>, StatusCode> {
    let Json(req) = req.map_err(|_| StatusCode::BAD_REQUEST)?;
    service_offerings::action(
        &a.db,
        actor(&a).await?,
        &id,
        req.action.as_deref().unwrap_or_default(),
    )
    .await
    .map(Json)
}
