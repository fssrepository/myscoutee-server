use crate::domain::{
    administration::service::administrative_actor::resolve,
    payments::service::payment_simulator_registration_client::{
        GatewayConfigurationAccess, simulator_access,
    },
};
use axum::{Json, Router, extract::State, http::StatusCode, routing::post};
use myscoutee_base::domain::accounts::{AccountLogin, auth::Authenticated};
use std::sync::Arc;

pub fn routes(login: Arc<AccountLogin>) -> Router {
    Router::new()
        .route(
            "/admin/payment-simulator/configuration-access",
            post(access::<false>),
        )
        .route(
            "/admin/payment-simulator/authorization-access",
            post(access::<true>),
        )
        .with_state(login)
}

async fn access<const AUTHORIZATION: bool>(
    State(login): State<Arc<AccountLogin>>,
    a: Authenticated,
) -> Result<Json<GatewayConfigurationAccess>, StatusCode> {
    let uid = &a.principal.actor.user_id;
    let account = a
        .principal
        .user
        .as_ref()
        .and_then(|u| u.get_str("accountUserId").ok())
        .unwrap_or(uid);
    if !a.demo || !a.principal.admin || uid.is_empty() || !account.trim().starts_with("admin-demo-")
    {
        return Err(StatusCode::FORBIDDEN);
    }
    let admin = resolve(&login, &a, uid).await?;
    Ok(Json(
        simulator_access(&a.db, admin.group.as_deref(), AUTHORIZATION).await?,
    ))
}
