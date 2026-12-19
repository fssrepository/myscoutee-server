use super::super::{
    dto::game_dtos::{UserGameCardsQueryRequest, UserGameCardsQueryResponse},
    service::home_game_cards::query_cards,
};
use axum::{Json, extract::rejection::JsonRejection, http::StatusCode};
use myscoutee_base::domain::accounts::auth::Authenticated;

pub(super) async fn query(
    a: Authenticated,
    body: Result<Json<UserGameCardsQueryRequest>, JsonRejection>,
) -> Result<Json<UserGameCardsQueryResponse>, StatusCode> {
    let q = body.map_err(|_| StatusCode::BAD_REQUEST)?.0;
    let Some(viewer) = a.principal.user.as_ref() else {
        return Ok(Json(UserGameCardsQueryResponse::default()));
    };
    query_cards(&a.db, viewer, q)
        .await
        .map(Json)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}
