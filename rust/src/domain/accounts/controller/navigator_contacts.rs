use super::super::{
    dto::navigator_contacts_dtos::{
        ContactChatAccessCommand, ContactChatAccessSnapshot, NavigatorContact,
    },
    service::{contact_chat_access_workflow::change_access, navigator_contacts as service},
};
use axum::{
    Json, Router,
    body::Bytes,
    extract::{Path, State, rejection::JsonRejection},
    http::StatusCode,
    routing::{delete, get, put},
};
use myscoutee_base::domain::accounts::{AccountLogin, auth::Authenticated};
use serde::Deserialize;
use serde_json::Value;
use std::sync::Arc;
pub(super) fn routes() -> Router<Arc<AccountLogin>> {
    Router::new()
        .route("/navigator/contacts", get(contacts).put(save))
        .route("/navigator/contacts/{contactId}", delete(remove))
        .route("/navigator/contacts/{userId}/profile", get(profile))
        .route("/navigator/contacts/chat-access", get(snapshot))
        .route("/navigator/contacts/{userId}/chat-access", put(change))
}
type ContactList = Result<Json<Vec<NavigatorContact>>, StatusCode>;
async fn contacts(a: Authenticated) -> ContactList {
    service::contacts(&a.db, a.selected_id().unwrap_or_default())
        .await
        .map(Json)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}
#[derive(Deserialize, Default)]
struct SaveRequest {
    contacts: Option<Vec<Option<NavigatorContact>>>,
}
async fn save(a: Authenticated, body: Bytes) -> ContactList {
    let request = if body.is_empty() {
        None
    } else {
        serde_json::from_slice::<Option<SaveRequest>>(&body).map_err(|_| StatusCode::BAD_REQUEST)?
    };
    let items = request
        .and_then(|r| r.contacts)
        .unwrap_or_default()
        .into_iter()
        .flatten()
        .collect();
    service::save_contacts(&a.db, a.selected_id().unwrap_or_default(), items, None)
        .await
        .map(Json)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}
async fn remove(a: Authenticated, Path(id): Path<String>) -> ContactList {
    service::save_contacts(
        &a.db,
        a.selected_id().unwrap_or_default(),
        vec![],
        Some(&id),
    )
    .await
    .map(Json)
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}
async fn profile(a: Authenticated, Path(id): Path<String>) -> Result<Json<Value>, StatusCode> {
    let viewer = a.principal.user.unwrap_or_default();
    service::contact_profile(&a.db, &viewer, &id)
        .await
        .map(Json)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}
async fn snapshot(a: Authenticated) -> Result<Json<ContactChatAccessSnapshot>, StatusCode> {
    service::snapshot(&a.db, a.selected_id().unwrap_or_default())
        .await
        .map(Json)
}
async fn change(
    State(login): State<Arc<AccountLogin>>,
    a: Authenticated,
    Path(id): Path<String>,
    body: Result<Json<ContactChatAccessCommand>, JsonRejection>,
) -> Result<Json<ContactChatAccessSnapshot>, StatusCode> {
    let cmd = body.map_err(|_| StatusCode::BAD_REQUEST)?.0;
    change_access(
        &login.roles(a.demo).outbox,
        a.selected_id().unwrap_or_default(),
        &id,
        cmd,
    )
    .await?;
    snapshot(a).await
}
