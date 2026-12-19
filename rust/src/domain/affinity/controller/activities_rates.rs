use super::super::{
    dto::rates_dtos::{ActivityRatePageResponse, RateMenuItem, RateQuery},
    service::{activity_rate_page::query_page, user_rates::query_rates},
};
use axum::{Json, Router, extract::Query, http::StatusCode, routing::get};
use myscoutee_base::domain::accounts::{AccountLogin, auth::Authenticated};
use serde::Deserialize;
use std::sync::Arc;
pub fn routes(login: Arc<AccountLogin>) -> Router {
    Router::new()
        .route("/activities/rates", get(rates))
        .route("/activities/rates/page", get(page))
        .route(
            "/user-rates/sync",
            axum::routing::post(super::user_rates::sync),
        )
        .with_state(login)
}
#[derive(Deserialize)]
struct RatesRequest {
    #[serde(rename = "userId")]
    _user_id: String,
    #[serde(rename = "campaignId")]
    campaign_id: Option<String>,
}
async fn rates(
    a: Authenticated,
    Query(q): Query<RatesRequest>,
) -> Result<Json<Vec<RateMenuItem>>, StatusCode> {
    let Some(user) = a.principal.user.as_ref() else {
        return Ok(Json(vec![]));
    };
    query_rates(&a.db, user, q.campaign_id.as_deref().unwrap_or_default())
        .await
        .map(Json)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}
async fn page(
    a: Authenticated,
    Query(q): Query<RateQuery>,
) -> Result<Json<ActivityRatePageResponse>, StatusCode> {
    let Some(user) = a.principal.user.as_ref() else {
        return Ok(Json(ActivityRatePageResponse::default()));
    };
    query_page(&a.db, user, q)
        .await
        .map(Json)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}
