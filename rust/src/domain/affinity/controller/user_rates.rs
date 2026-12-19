use super::super::{
    dto::rates_dtos::{UserRatesSyncRequest, UserRatesSyncResponse},
    service::user_rates_sync::sync_rates,
};
use axum::{
    Json,
    extract::{State, rejection::JsonRejection},
    http::StatusCode,
};
use myscoutee_base::domain::{
    accounts::{AccountLogin, auth::Authenticated},
    administration::{AdminTelemetryEvent, service::admin_telemetry},
};
use std::sync::Arc;
pub(super) async fn sync(
    State(login): State<Arc<AccountLogin>>,
    a: Authenticated,
    req: Result<Json<UserRatesSyncRequest>, JsonRejection>,
) -> Result<Json<UserRatesSyncResponse>, StatusCode> {
    let Json(req) = req.map_err(|_| StatusCode::BAD_REQUEST)?;
    let viewer = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    let actor = viewer
        .get_str("userId")
        .ok()
        .filter(|v| !v.is_empty())
        .ok_or(StatusCode::UNAUTHORIZED)?;
    let (res, count) = sync_rates(&login.roles(a.demo).outbox, viewer, req)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    if count > 0 {
        admin_telemetry::record(
            &a.redis,
            a.demo,
            None,
            AdminTelemetryEvent {
                event_key: "rates.synced".into(),
                domain: "matching".into(),
                actor_user_id: actor.into(),
                amount: Some(count),
                ..Default::default()
            },
        )
        .await;
    }
    Ok(Json(res))
}
