use mongodb::{
    Database,
    bson::{Bson, Document, doc},
    error::{Error, Result},
};

// Update counters and the receipt atomically for each affected account. A retry
// may have to finish a change that already reached some of the accounts.
pub async fn apply_feedback_receipt(db: &Database, change: &Document) -> Result<()> {
    let id = change.get_str("id").map_err(Error::custom)?;
    if id.len() != 32
        || !id
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    {
        return Err(Error::custom("invalid feedback counter receipt"));
    }
    let marker = format!("feedbackCounterReceipts.{id}");
    for (user, value) in change.get_document("deltas").map_err(Error::custom)? {
        let delta = value
            .as_document()
            .ok_or_else(|| Error::custom("invalid feedback counter delta"))?;
        let mut counts = Document::new();
        for key in ["ownEvents", "pending", "feedbacked", "removed"] {
            let amount = match delta.get(key) {
                Some(n @ (Bson::Int32(_) | Bson::Int64(_))) => n.clone(),
                None => Bson::Int32(0),
                _ => return Err(Error::custom("invalid feedback increment")),
            };
            let before = doc! {"$ifNull":[format!("$activities.feedbackCounts.{key}"),0]};
            counts.insert(key, doc! {"$max":[0,{"$add":[before,amount]}]});
        }
        let activities = doc! {"$mergeObjects":["$activities",{"feedbackCounts":counts}]};
        let total = doc! {"$add":["$activities.feedbackCounts.pending","$activities.feedbackCounts.ownEvents",{"$ifNull":["$menuCounters.feedback",0]}]};
        db.collection::<Document>("users")
            .update_one(
                doc! {"userId":user,&marker:{"$ne":true}},
                vec![
                    doc! {"$set":{"activities":activities}},
                    doc! {"$set":{"activities.feedback":total,&marker:true}},
                ],
            )
            .await?;
    }
    Ok(())
}
