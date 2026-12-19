use super::super::{
    document::user_page_filter_preferences::EventExploreFilters,
    service::user_page_filter_preferences::page_filter,
};
use axum::{
    Json,
    extract::{Query, rejection::JsonRejection},
    http::StatusCode,
};
use myscoutee_base::domain::accounts::auth::Authenticated;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Request {
    page_key: String,
    filters: Option<EventExploreFilters>,
}

pub(super) async fn get_page(
    a: Authenticated,
    Query(req): Query<Request>,
) -> Result<Json<EventExploreFilters>, StatusCode> {
    let id = a.selected_id().ok_or(StatusCode::UNAUTHORIZED)?;
    Ok(Json(
        page_filter(&a.db, id, &req.page_key, None)
            .await?
            .unwrap_or_default(),
    ))
}
pub(super) async fn save_page(
    a: Authenticated,
    body: Result<Json<Request>, JsonRejection>,
) -> Result<(), StatusCode> {
    let req = body.map_err(|_| StatusCode::BAD_REQUEST)?.0;
    let id = a.selected_id().ok_or(StatusCode::UNAUTHORIZED)?;
    let filters = req.filters.ok_or(StatusCode::BAD_REQUEST)?;
    page_filter(&a.db, id, &req.page_key, Some(filters)).await?;
    Ok(())
}
