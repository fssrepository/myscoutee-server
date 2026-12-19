use super::super::{
    dto::photo_feed_dtos::{FeedCreate, FeedSync},
    service::photo_feed as feed,
};
use axum::{
    Json, Router,
    extract::{Path, Query, rejection::JsonRejection},
    http::StatusCode,
    routing::{delete, get, post},
};
use mongodb::bson::Document;
use myscoutee_base::domain::accounts::{AccountLogin, auth::Authenticated};
use serde::Deserialize;
use serde_json::Value;
use std::sync::Arc;
pub fn routes(login: Arc<AccountLogin>) -> Router {
    Router::new()
        .route("/activities/feed", get(page).post(create))
        .route("/activities/feed/events", get(events))
        .route("/activities/feed/page", post(sync_page))
        .route("/activities/feed/seen", post(seen))
        .route("/activities/feed/{id}", delete(remove))
        .with_state(login)
}
type ResultJson = Result<Json<Value>, StatusCode>;
fn actor(a: &Authenticated) -> Result<&Document, StatusCode> {
    a.principal
        .user
        .as_ref()
        .filter(|_| a.selected_id().is_some())
        .ok_or(StatusCode::UNAUTHORIZED)
}
#[derive(Deserialize)]
struct Identity {
    #[serde(rename = "userId")]
    _id: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FeedQuery {
    #[serde(rename = "userId")]
    _id: String,
    page_size: Option<String>,
    cursor: Option<String>,
    status: Option<String>,
}
impl FeedQuery {
    fn size(&self) -> Result<i32, StatusCode> {
        self.page_size
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or("10")
            .parse()
            .map_err(|_| StatusCode::BAD_REQUEST)
    }
}
async fn page(a: Authenticated, Query(q): Query<FeedQuery>) -> ResultJson {
    let query = FeedSync {
        page_size: q.size()?,
        cursor: q.cursor,
        status: q
            .status
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "public".into()),
        ..Default::default()
    };
    feed::page(&a.db, actor(&a)?, query, false).await.map(Json)
}
async fn events(a: Authenticated, Query(q): Query<FeedQuery>) -> ResultJson {
    feed::events(&a.db, actor(&a)?, q.size()?, q.cursor.as_deref())
        .await
        .map(Json)
}
async fn create(a: Authenticated, body: Result<Json<FeedCreate>, JsonRejection>) -> ResultJson {
    let Json(req) = body.map_err(|_| StatusCode::BAD_REQUEST)?;
    feed::create(&a.db, actor(&a)?, req).await.map(Json)
}
async fn sync_page(a: Authenticated, body: Result<Json<FeedSync>, JsonRejection>) -> ResultJson {
    let Json(req) = body.map_err(|_| StatusCode::BAD_REQUEST)?;
    feed::page(&a.db, actor(&a)?, req, true).await.map(Json)
}
async fn seen(
    a: Authenticated,
    body: Result<Json<FeedSync>, JsonRejection>,
) -> Result<Json<Vec<String>>, StatusCode> {
    let Json(req) = body.map_err(|_| StatusCode::BAD_REQUEST)?;
    feed::seen(&a.db, actor(&a)?, req.post_ids, 50)
        .await
        .map(Json)
}
async fn remove(a: Authenticated, Path(id): Path<String>, Query(_): Query<Identity>) -> ResultJson {
    feed::remove(&a.db, actor(&a)?, &id).await.map(Json)
}
