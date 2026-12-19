use crate::common::measurement::mongo_evidence::Evidence;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
};
use std::collections::HashSet;

pub async fn eligible(
    db: &Database,
    batch: &[Evidence],
) -> mongodb::error::Result<HashSet<String>> {
    let mut ids = Vec::new();
    for id in batch.iter().filter_map(|e| e.user_id.as_deref()) {
        if ids.last() != Some(&id) {
            ids.push(id);
        }
    }
    let mut allowed = HashSet::new();
    if ids.is_empty() {
        return Ok(allowed);
    }
    let mut users = db
        .collection::<Document>("users")
        .find(doc! {
        "userId":{"$in":ids},"networkMeasurementExcluded":{"$ne":true},
        "status":{"$nin":["D","B","I"]},"profileStatus":{"$nin":["deleted","blocked","inactive"]},
        "hostTier":{"$not":{"$regex":"^admin$","$options":"i"}},
        "statusText":{"$not":{"$regex":"^admin workspace$","$options":"i"}},
        })
        .projection(doc! {"_id":0,"userId":1})
        .await?;
    while let Some(user) = users.try_next().await? {
        if let Ok(id) = user.get_str("userId") {
            allowed.insert(id.to_owned());
        }
    }
    Ok(allowed)
}
