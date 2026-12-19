use super::super::service::{operator_network::NetworkQuery, operator_registry::OperatorRegistry};
use axum::{extract::Query, http::StatusCode};
use serde_json::Value;

pub(super) async fn handle(
    s: &OperatorRegistry<'_>,
    uri: &axum::http::Uri,
    group: Option<&str>,
    body: &[u8],
) -> Result<Value, StatusCode> {
    if uri.path() == "/operator/announcements" {
        let Query(q) = Query::try_from_uri(uri).map_err(|_| StatusCode::BAD_REQUEST)?;
        return s.announcements(q).await;
    }
    if !uri.path().starts_with("/operator/leaderboard") {
        return action(s, uri.path(), body).await;
    }
    let Query(q) = Query::<NetworkQuery>::try_from_uri(uri).map_err(|_| StatusCode::BAD_REQUEST)?;
    if group.is_some_and(|id| id.trim().is_empty()) {
        return Err(StatusCode::BAD_REQUEST);
    }
    s.leaderboard(group.unwrap_or_default(), q).await
}

#[derive(Default, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct ActionBody {
    action: Option<String>,
    operator_name: Option<String>,
    operator_avatar_url: Option<String>,
    client_token: Option<String>,
    token_ttl_seconds: Option<i64>,
    token_id: Option<String>,
    link_id: Option<String>,
    reference_id: Option<String>,
    idempotency_key: Option<String>,
}
async fn action(s: &OperatorRegistry<'_>, path: &str, body: &[u8]) -> Result<Value, StatusCode> {
    use crate::domain::registry::Action;
    let b = match path {
        "/operator/network/actions"
        | "/operator/claim/client-token/revoke"
        | "/operator/claim/group-link/revoke" => {
            serde_json::from_slice::<ActionBody>(body).map_err(|_| StatusCode::BAD_REQUEST)?
        }
        _ if body.is_empty() => ActionBody::default(),
        _ => serde_json::from_slice::<Option<ActionBody>>(body)
            .map_err(|_| StatusCode::BAD_REQUEST)?
            .unwrap_or_default(),
    };
    let mut q = Action {
        idempotency_key: b.idempotency_key.unwrap_or_default(),
        ..Default::default()
    };
    q.action = match path {
        "/operator/network/actions" => {
            let action = b.action.as_deref().unwrap_or_default().trim();
            if action.is_empty() || action == "claim" {
                return Err(StatusCode::BAD_REQUEST);
            }
            q.operator_name = b.operator_name.unwrap_or_default();
            q.operator_avatar_url = b.operator_avatar_url.unwrap_or_default();
            q.client_token = b.client_token.unwrap_or_default();
            q.token_ttl_seconds = b.token_ttl_seconds.unwrap_or_default();
            q.token_id = b.token_id.unwrap_or_default();
            q.link_id = b.link_id.unwrap_or_default();
            action
        }
        "/operator/claim/withdraw" => "withdraw-claim",
        "/operator/claim/client-token" => {
            q.token_ttl_seconds = b.token_ttl_seconds.unwrap_or_default();
            "issue-client-token"
        }
        "/operator/claim/client-token/revoke" => {
            q.token_id = b.reference_id.unwrap_or_default();
            "revoke-client-token"
        }
        "/operator/claim/group-link/revoke" => {
            q.link_id = b.reference_id.unwrap_or_default();
            "revoke-group-link"
        }
        "/operator/deployment/deactivate" => "deactivate-deployment",
        "/operator/deployment/reactivate" => "reactivate-deployment",
        _ => return Err(StatusCode::NOT_FOUND),
    }
    .to_owned();
    s.apply_action(q).await
}

pub(super) async fn claim(
    s: &OperatorRegistry<'_>,
    body: &[u8],
    key: &str,
    user: Option<&mongodb::bson::Document>,
) -> Result<Value, StatusCode> {
    let request = serde_json::from_slice(body).map_err(|_| StatusCode::BAD_REQUEST)?;
    let avatar = user
        .and_then(|u| u.get_array("images").ok())
        .and_then(|images| {
            images
                .iter()
                .filter_map(|v| v.as_str())
                .map(str::trim)
                .find(|u| u.starts_with("https://"))
        })
        .unwrap_or_default();
    s.claim_mutation(Some(request), "", key, avatar).await
}

pub(super) async fn redeem(s: &OperatorRegistry<'_>, body: &[u8]) -> Result<Value, StatusCode> {
    let q: ActionBody = serde_json::from_slice(body).map_err(|_| StatusCode::BAD_REQUEST)?;
    s.claim_mutation(
        None,
        q.client_token.as_deref().unwrap_or_default(),
        q.idempotency_key.as_deref().unwrap_or_default(),
        "",
    )
    .await
}
