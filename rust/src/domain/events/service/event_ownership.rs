use mongodb::{
    Database,
    bson::{Document, doc},
    error::Result,
};
use myscoutee_base::common::mongo_id;

pub async fn shared_event(db: &Database, id: &str) -> Result<Option<Document>> {
    let events = db.collection::<Document>("events");
    let projection =
        doc! {"sourceId":1,"title":1,"timeframe":1,"subtitle":1,"imageUrl":1,"sourceLink":1};
    // A direct document reference takes precedence over a logical event id.
    for filter in [
        doc! {"_id":mongo_id::value(id)},
        doc! {"sourceId":id,"status":{"$nin":["DR","T","UR","B","D","I"]}},
        doc! {"sourceId":id},
    ] {
        if let Some(row) = events
            .find_one(filter)
            .projection(projection.clone())
            .await?
        {
            return Ok(Some(row));
        }
    }
    Ok(None)
}

pub async fn find_by_id_or_source_id(db: &Database, id: &str) -> Result<Option<Document>> {
    db.collection::<Document>("events").find_one(doc!{"$or":[{"_id":mongo_id::value(id)},{"sourceId":id}]}).projection(doc!{"sourceId":1,"title":1,"creatorUserId":1,"ownerUserId":1,"status":1,"startAtIso":1,"endAtIso":1,"subEvents.id":1,"subEvents.startAt":1,"subEvents.endAt":1}).await
}

use futures_util::TryStreamExt;

pub async fn chat_navigation_events(db: &Database, ids: &[String]) -> Result<Vec<Document>> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    db.collection::<Document>("events").find(doc!{"sourceId":{"$in":ids.to_vec()}})
 .projection(doc!{"sourceId":1,"ownerUserId":1,"creatorUserId":1,"admins":1,"title":1,"pendingMembers":1,"subEvents":1}).await?.try_collect().await
}

pub fn normalized_status(value: &str) -> String {
    match value.trim() {
        "active" => "A",
        "draft" => "DR",
        "trashed" | "trash" => "T",
        "under-review" | "under review" => "UR",
        "blocked" => "B",
        "deleted" => "D",
        "inactive" => "I",
        other => return other.to_uppercase(),
    }
    .to_owned()
}

// ActivityEvent.getStatus treats a missing or unknown stored value as active.
pub fn stored_status(event: &Document) -> &str {
    match event.get_str("status").unwrap_or_default().trim() {
        value @ ("DR" | "T" | "UR" | "B" | "D" | "I") => value,
        _ => "A",
    }
}
