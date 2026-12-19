use crate::domain::events::{
    dto::mingle_dtos::{MingleActionRequest, MingleState},
    service::activities_mingle::{self, MingleError},
};
use axum::{
    Json,
    extract::{Query, State, rejection::JsonRejection},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use myscoutee_base::domain::accounts::{AccountLogin, auth::Authenticated};
use serde::Deserialize;
use std::sync::Arc;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct StateQuery {
    #[serde(rename = "userId")]
    _user_id: String,
    event_id: Option<String>,
    round_number: Option<i32>,
}

fn response(result: Result<Option<MingleState>, MingleError>) -> Response {
    match result {
        Ok(Some(state)) => Json(state).into_response(),
        Ok(None) => StatusCode::OK.into_response(),
        Err(e) => (e.status, Json(e)).into_response(),
    }
}

pub(super) async fn mingle_state(
    a: Authenticated,
    Query(q): Query<StateQuery>,
) -> Result<Response, StatusCode> {
    let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    Ok(response(
        activities_mingle::query_mingle(
            &a.db,
            user,
            q.event_id.as_deref().unwrap_or_default().trim(),
            q.round_number.unwrap_or_default(),
        )
        .await,
    ))
}

pub(super) async fn mingle_action(
    State(login): State<Arc<AccountLogin>>,
    a: Authenticated,
    body: Result<Json<MingleActionRequest>, JsonRejection>,
) -> Result<Response, StatusCode> {
    let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    let Json(q) = body.map_err(|_| StatusCode::BAD_REQUEST)?;
    let outbox = login.roles(a.demo).outbox;
    Ok(response(
        activities_mingle::apply_mingle(&a.db, user, &outbox, q).await,
    ))
}
