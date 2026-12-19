use super::super::service::user_experience_profiles;
use axum::{
    Json,
    body::Bytes,
    http::{Method, StatusCode},
};
use mongodb::bson::Document;
use myscoutee_base::domain::accounts::auth::Authenticated;
use serde_json::{Value, json};
pub(super) async fn handle(
    a: Authenticated,
    method: Method,
    body: Bytes,
) -> Result<Json<Value>, StatusCode> {
    let Some(u) = a.principal.user.as_ref() else {
        return Ok(Json(json!({"userId":null,"entries":[]})));
    };
    let id = a.selected_id().ok_or(StatusCode::UNAUTHORIZED)?;
    let entries = if method == Method::POST {
        let request = if body.is_empty() {
            Document::new()
        } else {
            serde_json::from_slice::<Option<Document>>(&body)
                .map_err(|_| StatusCode::BAD_REQUEST)?
                .unwrap_or_default()
        };
        user_experience_profiles::save(&a.db, u, &request).await
    } else {
        user_experience_profiles::experiences(&a.db, id).await
    }
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(Json(json!({"userId":id,"entries":entries})))
}
