use crate::domain::{
    accounts::service::home_user_profile::game_card,
    events::{
        dto::activity_invite_dtos::InviteCandidatesRequest, service::activities_invite_candidates,
    },
    groups::service::{community_group_members::require_admin, community_group_reads::actor},
};
use axum::{Json, extract::rejection::JsonRejection, http::StatusCode};
use myscoutee_base::domain::accounts::auth::Authenticated;
use serde_json::Value;

pub(super) async fn candidates(
    a: Authenticated,
    body: Result<Json<InviteCandidatesRequest>, JsonRejection>,
) -> Result<Json<Value>, StatusCode> {
    let q = body.map_err(|_| StatusCode::BAD_REQUEST)?.0;
    let mut user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    let kind = q.owner_type.as_deref().unwrap_or_default().trim();
    let id = q.owner_id.as_deref().unwrap_or_default().trim();
    let account;
    if q.purpose.as_deref() != Some("payment")
        && !id.is_empty()
        && (kind == "community" || kind == "asset" && user.get_str("accountUserId") == Ok(id))
    {
        account = actor(&a.db, user).await?;
        if kind == "community" {
            require_admin(&a.db, &account, id).await?
        }
        user = &account;
    }
    activities_invite_candidates::query(&a.db, user, q, game_card)
        .await
        .map(Json)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}
