use mongodb::bson::{Bson, Document};
use serde_json::{Value, json};
pub fn feed_post(p: &Document, status: Option<&Bson>, counts: Option<&Document>) -> Value {
    json!({"id":p.get("_id"),"creatorUserId":p.get("creatorUserId"),"creatorName":p.get("creatorName"),"creatorAvatarUrl":p.get("creatorAvatarUrl"),"createdAtIso":p.get("createdAtIso"),"imageUrls":p.get("imageUrls"),"imageDetails":p.get("imageDetails"),"distanceKm":p.get_f64("distanceMeters").unwrap_or_default()/1000.0,"moderationStatus":status,"feedCounters":counts})
}
