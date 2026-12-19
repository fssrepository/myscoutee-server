use crate::{
    common::dto::shared_dtos::{
        ActivitySubEventAssetRemovalRequest, ActivitySubEventResourceReadReceipt,
        ActivitySubEventResourceReadRequest, SubEventSupplyContributionPage,
    },
    domain::events::{
        dto::activity_resource_dtos::{
            ActivitySubEventResourceScope, ActivitySubEventResourceState,
        },
        service::{activities_resources, activity_resource_assignment},
    },
};
use axum::{
    Json, Router,
    extract::{Query, State, rejection::JsonRejection},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use myscoutee_base::domain::accounts::{AccountLogin, auth::Authenticated};
use serde::Deserialize;
use std::sync::Arc;

pub(super) fn routes() -> Router<Arc<AccountLogin>> {
    Router::new()
        .route(
            "/activities/events/subevent-resources/replace",
            post(replace_resources),
        )
        .route(
            "/activities/events/subevent-resources/remove-assignment",
            post(remove_assignment),
        )
        .route("/activities/events/subevent-resources", get(resource_state))
        .route(
            "/activities/events/subevent-resources/scope",
            get(resource_scope),
        )
        .route(
            "/activities/events/subevent-resources/read",
            post(mark_read),
        )
        .route(
            "/activities/events/subevent-resources/contributions",
            get(contributions),
        )
}
async fn mark_read(
    a: Authenticated,
    body: Result<Json<ActivitySubEventResourceReadRequest>, JsonRejection>,
) -> Result<Json<ActivitySubEventResourceReadReceipt>, StatusCode> {
    let q = body.map_err(|_| StatusCode::BAD_REQUEST)?.0;
    let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    activities_resources::mark_resource_read(&a.db, user, q)
        .await
        .map(Json)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ContributionQuery {
    owner_id: String,
    sub_event_id: String,
    #[serde(rename = "assetOwnerUserId")]
    _asset_owner_user_id: String,
    asset_id: String,
    page: Option<i32>,
    page_size: Option<i32>,
}

async fn contributions(
    a: Authenticated,
    Query(q): Query<ContributionQuery>,
) -> Result<Json<SubEventSupplyContributionPage>, StatusCode> {
    let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    activities_resources::supply_contributions(
        &a.db,
        user,
        q.owner_id.trim(),
        q.sub_event_id.trim(),
        q.asset_id.trim(),
        q.page.unwrap_or(0),
        q.page_size.unwrap_or(12),
    )
    .await
    .map(Json)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResourceQuery {
    owner_id: String,
    sub_event_id: String,
    asset_owner_user_id: String,
}

async fn resource_state(
    a: Authenticated,
    Query(q): Query<ResourceQuery>,
) -> Result<Response, StatusCode> {
    let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    let rows = activities_resources::resource_states(
        &a.db,
        user,
        q.owner_id.trim(),
        q.sub_event_id.trim(),
        Some(q.asset_owner_user_id.trim()),
    )
    .await?;
    Ok(match rows.into_iter().next() {
        Some(state) => Json(state).into_response(),
        None => StatusCode::OK.into_response(),
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScopeQuery {
    owner_id: String,
    sub_event_id: String,
    #[serde(rename = "viewerUserId")]
    _viewer_user_id: String,
}

async fn resource_scope(
    a: Authenticated,
    Query(q): Query<ScopeQuery>,
) -> Result<Json<ActivitySubEventResourceScope>, StatusCode> {
    let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    activities_resources::query_resource_scope(
        &a.db,
        user,
        q.owner_id.trim(),
        q.sub_event_id.trim(),
    )
    .await
    .map(Json)
}

async fn remove_assignment(
    State(login): State<Arc<AccountLogin>>,
    a: Authenticated,
    body: Result<Json<ActivitySubEventAssetRemovalRequest>, JsonRejection>,
) -> Result<Response, StatusCode> {
    let q = body.map_err(|_| StatusCode::BAD_REQUEST)?.0;
    let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    let result =
        activities_resources::remove_assignment(&a.db, user, q, &login.roles(a.demo).outbox)
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(match result {
        Some(state) => Json(state).into_response(),
        None => StatusCode::OK.into_response(),
    })
}

async fn replace_resources(
    State(login): State<Arc<AccountLogin>>,
    a: Authenticated,
    body: Result<Json<ActivitySubEventResourceState>, JsonRejection>,
) -> Result<Response, StatusCode> {
    let q = body.map_err(|_| StatusCode::BAD_REQUEST)?.0;
    let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    let result =
        activity_resource_assignment::replace(&a.db, user, q, &login.roles(a.demo).outbox).await?;
    Ok(match result {
        Some(state) => Json(state).into_response(),
        None => StatusCode::OK.into_response(),
    })
}
