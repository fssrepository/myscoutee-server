use super::super::document::user_page_filter_preferences::{
    EventExploreFilters, UserPageFilterPreferences,
};
use axum::http::StatusCode;
use mongodb::{
    Database,
    bson::{self, doc},
};
use myscoutee_base::common::iso;
use time::OffsetDateTime;
pub async fn page_filter(
    db: &Database,
    id: &str,
    page: &str,
    save: Option<EventExploreFilters>,
) -> Result<Option<EventExploreFilters>, StatusCode> {
    if page != "event-explore" {
        return Err(StatusCode::BAD_REQUEST);
    }
    let query = doc! {"_id":format!("{id}:{page}"),"userId":id,"pageKey":page};
    let coll = db.collection::<UserPageFilterPreferences>("userPageFilterPreferences");
    let Some(mut value) = save else {
        let stored = coll
            .find_one(query)
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        return Ok(Some(stored.map(|row| row.filters).unwrap_or_default()));
    };
    value.mode = value.mode.trim().to_owned();
    value.topic = value.topic.trim().to_owned();
    if !matches!(value.mode.as_str(), "" | "Casual" | "Tournament" | "Mingle")
        || value.topic.encode_utf16().count() > 200
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    let record = bson::to_document(&value).map_err(|_| StatusCode::BAD_REQUEST)?;
    coll.update_one(
        query,
        doc! {"$set":{"filters":record,"updatedAt":iso(OffsetDateTime::now_utc())}},
    )
    .upsert(true)
    .await
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(None)
}
