use crate::domain::affinity::service::affinity_recompute_task::event_members_changed;
use crate::domain::integrations::service::integration_participant_invite;
use axum::{
    Json, Router,
    extract::rejection::JsonRejection,
    http::{StatusCode, header},
    response::IntoResponse,
    routing::post,
};
use myscoutee_base::domain::accounts::{AccountLogin, auth::Authenticated};
use serde::Deserialize;
use std::sync::Arc;

pub fn routes(login: Arc<AccountLogin>) -> Router {
    Router::new()
        .route("/auth/me/partner-invite/link", post(link))
        .route("/auth/me/partner-invite/claim", post(claim))
        .with_state(login)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Link {
    owner_type: String,
    entity_id: String,
}
async fn link(
    a: Authenticated,
    body: Result<Json<Link>, JsonRejection>,
) -> Result<impl IntoResponse, StatusCode> {
    let Json(req) = body.map_err(|_| StatusCode::BAD_REQUEST)?;
    let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    let result =
        integration_participant_invite::external_link(&a.db, user, &req.owner_type, &req.entity_id)
            .await?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(result)))
}

#[derive(Deserialize)]
struct Claim {
    token: Option<String>,
}
async fn claim(
    axum::extract::State(login): axum::extract::State<Arc<AccountLogin>>,
    a: Authenticated,
    body: Result<Json<Claim>, JsonRejection>,
) -> Result<impl IntoResponse, StatusCode> {
    use crate::domain::{
        accounts::service::user_activity_counters::refresh_event_counters,
        integrations::service::integration_participant_claim,
    };
    use myscoutee_base::domain::administration::{AdminTelemetryEvent, service::admin_telemetry};
    let Json(req) = body.map_err(|_| StatusCode::BAD_REQUEST)?;
    let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    let result = integration_participant_claim::claim(
        &a.db,
        user,
        req.token.as_deref().unwrap_or_default(),
        &login.roles(a.demo).outbox,
    )
    .await?;
    let id = result.response["eventId"].as_str().unwrap_or_default();
    if let Some(uid) = result.changed_user {
        let (key, actor, amount) = if let Some(owner) = result.invited_by {
            ("event.member.invited", owner, Some(1))
        } else {
            event_members_changed(&a.db, id, &uid)
                .await
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
            ("event.member.joined", uid.clone(), None)
        };
        admin_telemetry::record(
            &a.redis,
            a.demo,
            None,
            AdminTelemetryEvent {
                event_key: key.into(),
                domain: "events".into(),
                entity_id: id.into(),
                actor_user_id: actor,
                amount,
                ..Default::default()
            },
        )
        .await;
        refresh_event_counters(&a.db, &[uid])
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    }
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(result.response)))
}
