use super::super::{
    dto::auth_dtos::UserFilterPreferencesRequest, repository::user_filter_preferences,
};
use super::user_page_filter_preferences::{get_page, save_page};
use axum::{
    Json, Router,
    extract::rejection::JsonRejection,
    http::StatusCode,
    routing::{get, post},
};
use myscoutee_base::domain::accounts::{AccountLogin, auth::Authenticated};
use std::sync::Arc;
pub fn routes(
    login: Arc<AccountLogin>,
    labels: [myscoutee_base::domain::localization::Cache; 2],
) -> Router {
    Router::new()
        .route("/game-cards/query", post(super::game_cards::query))
        .merge(super::moderation_submission::routes(labels))
        .merge(super::organizer_following::routes())
        .merge(super::navigator_contacts::routes())
        .route("/auth/me/realtime/long-poll", post(realtime))
        .route("/auth/me/profile", post(save_profile))
        .route("/auth/me/profile-ext", post(save_profile))
        .route(
            "/auth/me/experiences",
            get(super::user_experiences::handle).post(super::user_experiences::handle),
        )
        .route("/auth/me/filter-preferences", post(save_filters))
        .route(
            "/auth/me/page-filter-preferences",
            get(get_page).post(save_page),
        )
        .with_state(login)
}
async fn save_filters(
    a: Authenticated,
    body: Result<Json<UserFilterPreferencesRequest>, JsonRejection>,
) -> Result<(), StatusCode> {
    let input = body.map_err(|_| StatusCode::BAD_REQUEST)?.0;
    if let (Some(id), Some(value)) = (a.selected_id(), input.filter_preferences) {
        user_filter_preferences::save(&a.db, id, value)
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
    }
    Ok(())
}
async fn save_profile(
    axum::extract::State(login): axum::extract::State<Arc<AccountLogin>>,
    a: Authenticated,
    uri: axum::http::Uri,
    body: Result<Json<serde_json::Value>, JsonRejection>,
) -> Result<axum::response::Response, StatusCode> {
    use axum::response::IntoResponse;
    let value = body.map_err(|_| StatusCode::BAD_REQUEST)?.0;
    let result =
        super::super::service::home_user_profile::save_profile(&login, a, &uri, value).await?;
    Ok(match result {
        Some(value) => Json(value).into_response(),
        None => StatusCode::OK.into_response(),
    })
}

async fn realtime(
    a: Authenticated,
    body: Result<Json<serde_json::Map<String, serde_json::Value>>, JsonRejection>,
) -> Result<axum::response::Response, StatusCode> {
    use axum::response::IntoResponse;
    let query = body.map_err(|_| StatusCode::BAD_REQUEST)?.0;
    let cursor = query
        .get("cursor")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    let result = super::super::service::realtime_snapshot::realtime(&a, cursor)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(match result {
        Some(value) => Json(value).into_response(),
        None => StatusCode::OK.into_response(),
    })
}
