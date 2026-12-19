use crate::domain::{
    accounts::api::profile_distances::distance, affinity::service::campaign_rating_evidence::Rating,
};
use mongodb::bson::{Bson, Document};
use myscoutee_base::domain::accounts::profile_strings;
use serde_json::{Value, json};
pub fn id(row: &Document) -> String {
    match row.get("_id") {
        Some(Bson::ObjectId(id)) => id.to_hex(),
        Some(Bson::String(s)) => s.clone(),
        _ => String::new(),
    }
}
pub fn item(row: &Document, owner: &Document, viewer: &Document, rating: Option<&Rating>) -> Value {
    let mut value = json!({
    "id":id(row),"ownerName":owner.get("name"),"ownerAvatarUrl":profile_strings(owner,"images").first(),"ownerCity":owner.get("city"),
    "distanceKm":distance(owner,viewer),"viewerRating":rating.map_or(0.,|r|r.score),
    "viewerRatingSnapshot":rating.map(|r|&r.snapshot),"ownCounters":null
    });
    for key in [
        "workspaceGroupId",
        "ownerUserId",
        "title",
        "description",
        "kind",
        "category",
        "imageUrls",
        "status",
        "createdAtIso",
        "updatedAtIso",
        "version",
    ] {
        value[key] = json!(row.get(key));
    }
    value["attachments"]=Value::Array(row.get_array("attachments").into_iter().flatten().filter_map(Bson::as_document).map(|file|json!({
 "name":file.get("name"),"url":file.get("url"),"mimeType":file.get("mimeType"),"sizeBytes":file.get("sizeBytes")
 })).collect());
    value
}
