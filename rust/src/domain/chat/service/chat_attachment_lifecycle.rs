use mongodb::{
    Database,
    bson::{Document, doc},
    error::{Error, Result},
};

// A delayed event or asset projection must never hide a more recent restoration.
pub async fn project_attachment(
    db: &Database,
    kind: &str,
    id: &str,
    revision: i64,
    available: bool,
    reason: &str,
) -> Result<()> {
    if !matches!(kind, "event" | "asset") || id.trim().is_empty() || revision < 0 {
        return Err(Error::custom("invalid attachment projection"));
    }
    let filter = doc! {"attachments":{"$elemMatch":{"type":kind,"entityId":id}}};
    let element = doc! {"attachment.type":kind,"attachment.entityId":id,"$or":[
    {"attachment.lifecycleRevision":{"$exists":false}},{"attachment.lifecycleRevision":{"$lte":revision}}]};
    let status = if available {
        "available"
    } else {
        "unavailable"
    };
    let fields = doc! {"attachments.$[attachment].status":status,"attachments.$[attachment].unavailableReason":(!available).then_some(reason.trim()),"attachments.$[attachment].lifecycleRevision":revision};
    db.collection::<Document>("chatMessages")
        .update_many(filter, doc! {"$set":fields})
        .array_filters(vec![element])
        .await?;
    Ok(())
}
