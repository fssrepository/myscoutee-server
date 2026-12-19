use super::{community_access::document_id, community_case_counter_work::text};
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
};
use reqwest::Url;
use serde_json::{Value, json};

fn valid(value: &str, limit: usize) -> bool {
    !value.is_empty()
        && value.encode_utf16().count() <= limit
        && !value.chars().any(char::is_control)
}
fn valid_url(s: &str) -> bool {
    if !valid(s, 2048) || s.contains([' ', '\\', '<', '>', '"', '{', '}', '|', '^', '\x60']) {
        return false;
    }
    let Some((_, tail)) = s.split_once("://") else {
        return false;
    };
    let authority = tail.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.is_empty() || authority.contains(['@', '_', '%']) || !authority.is_ascii() {
        return false;
    }
    Url::parse(s).is_ok_and(|url| {
        url.scheme() == "https"
            && url.has_host()
            && url.username().is_empty()
            && url.password().is_none()
    })
}
pub async fn available(db: &Database) -> Result<Value, StatusCode> {
    let error = |_| StatusCode::SERVICE_UNAVAILABLE;
    let mut rows = db
        .collection::<Document>("communityProviders")
        .find(doc! {"enabled":true})
        .sort(doc! {"sortOrder":1,"name":1,"_id":1})
        .await
        .map_err(error)?;
    let mut items = Vec::new();
    while let Some(row) = rows.try_next().await.map_err(error)? {
        let id = document_id(&row);
        let id = id.trim();
        let name = text(&row, "name").trim();
        let purpose = text(&row, "purpose").trim();
        let link = text(&row, "url").trim();
        if !valid(id, 80) || !valid(name, 120) || !valid(purpose, 240) || !valid_url(link) {
            return Err(StatusCode::INTERNAL_SERVER_ERROR);
        }
        items.push(json!({"id":id.to_lowercase(),"name":name,"purpose":purpose,"url":link,"configured":row.get_bool("configured")==Ok(true),"available":row.get_bool("available")==Ok(true)}));
    }
    Ok(Value::Array(items))
}
