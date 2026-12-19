use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
    error::Result,
};
use myscoutee_base::domain::accounts::service::home_user_profile::count;
use std::collections::HashMap;

pub async fn report_event(db: &Database, id: &str) -> Result<Document> {
    let mut rows=db.collection::<Document>("events").find(doc!{"sourceId":id})
 .projection(doc!{"ownerUserId":1,"creatorUserId":1,"admins":1,"title":1,"startAtIso":1,"status":1,"acceptedMembers":1}).await?;
    let mut best = Document::new();
    let priority = |d: &Document| (d.get_str("status") == Ok("A"), count(d, "acceptedMembers"));
    while let Some(row) = rows.try_next().await? {
        if priority(&row) >= priority(&best) {
            best = row;
        }
    }
    Ok(best)
}

pub fn report_organizer(row: &Document, target: &str) -> bool {
    if row.get_str("status") != Ok("A") || target.is_empty() {
        return false;
    }
    ["ownerUserId", "creatorUserId"]
        .iter()
        .any(|key| row.get_str(key).is_ok_and(|s| s.trim() == target))
        || row.get_array("admins").is_ok_and(|ids| {
            ids.iter()
                .any(|v| v.as_str().is_some_and(|s| s.trim() == target))
        })
}

pub async fn report_members(
    db: &Database,
    event: &str,
    actor: &str,
    target: &str,
) -> Result<HashMap<String, String>> {
    let mut rows = db
        .collection::<Document>("activityMembers")
        .find(doc! {"ownerType":"event","ownerId":event,"userId":{"$in":[actor,target]}})
        .projection(doc! {"userId":1,"syncKey":1,"status":1})
        .await?;
    let mut result = HashMap::new();
    while let Some(row) = rows.try_next().await? {
        if row.get_str("status").unwrap_or_default().trim() != "accepted" {
            continue;
        }
        let id = row
            .get_str("_id")
            .map(str::to_owned)
            .or_else(|_| row.get_object_id("_id").map(|v| v.to_hex()))
            .unwrap_or_default();
        let key = row.get_str("syncKey").unwrap_or_default().trim();
        if let Ok(user) = row.get_str("userId") {
            result.insert(
                user.to_owned(),
                if key.is_empty() { id } else { key.into() },
            );
        }
    }
    Ok(result)
}
