use mongodb::{
    Database,
    bson::{Document, doc},
    error::Result,
};

// Apply the review to all copies, preserving draft, trash and deletion states.
pub async fn apply_moderation(
    db: &Database,
    collection: &str,
    identity: &str,
    id: &str,
    version: i64,
    status: &str,
) -> Result<()> {
    let filter = doc! {identity:id,"$or":[{"moderationVersion":{"$lte":version}},{"moderationVersion":{"$exists":false}}]};
    let mut fields = doc! {"moderationStatus":{"$literal":status},"moderationVersion":version};
    if status == "accepted" {
        fields.insert("status",doc!{"$cond":[{"$eq":["$status","B"]},{"$ifNull":["$moderationPreviousStatus","$status"]},"$status"]});
        fields.insert("moderationPreviousStatus", "$$REMOVE");
    } else {
        let protected = doc! {"$in":["$status",["DR","T","D"]]};
        fields.insert("moderationPreviousStatus",doc!{"$cond":[&protected,"$moderationPreviousStatus",{"$ifNull":["$moderationPreviousStatus","$status","A"]}]});
        fields.insert("status", doc! {"$cond":[protected,"$status","B"]});
    }
    db.collection::<Document>(collection)
        .update_many(filter, vec![doc! {"$set":fields}])
        .await?;
    Ok(())
}
