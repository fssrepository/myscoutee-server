use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
    error::Result,
};
use std::collections::HashMap;
#[derive(Default)]
pub struct ProfileStatistics {
    pub status: HashMap<String, i64>,
    pub visibility: HashMap<String, i64>,
    pub genders: HashMap<String, i64>,
    pub active: HashMap<String, String>,
    pub names: HashMap<String, String>,
    pub graph_genders: HashMap<String, String>,
}

// The graph and the profile counters use the same users with different eligibility rules.
pub async fn read(db: &Database, group: Option<&str>) -> Result<ProfileStatistics> {
    let mut p = ProfileStatistics::default();
    let mut cur = db
        .collection::<Document>("users")
        .find(doc! {"workspaceGroupId":group})
        .projection(doc! {"userId":1,"profileStatus":1,"status":1,"hostTier":1,"name":1,"gender":1})
        .await?;
    while let Some(row) = cur.try_next().await? {
        let val = |k: &str| row.get_str(k).unwrap_or_default().trim();
        let id = val("userId");
        let gender = val("gender").to_lowercase();
        if !id.is_empty() {
            p.names.insert(
                id.to_owned(),
                match val("name") {
                    "" => id,
                    v => v,
                }
                .into(),
            );
            let normalized = match gender.as_str() {
                "woman" | "female" | "no" | "nő" => "female",
                "man" | "male" | "ferfi" | "férfi" => "male",
                _ => "",
            };
            if !normalized.is_empty() {
                p.graph_genders.insert(id.to_owned(), normalized.into());
            }
        }
        let key = match row.get("_id") {
            Some(Bson::ObjectId(oid)) => oid.to_hex(),
            _ => val("_id").into(),
        };
        if (if key.is_empty() { id } else { &key }).starts_with("admin-demo-") {
            continue;
        }
        let mut status = val("profileStatus").to_lowercase();
        if status.is_empty() {
            status = match val("status").to_uppercase().as_str() {
                "D" => "deleted",
                "B" => "blocked",
                "I" => "inactive",
                "F" => "friends only",
                "H" => "host only",
                _ => "public",
            }
            .into();
        }
        *p.status.entry(status.clone()).or_default() += 1;
        if !matches!(status.as_str(), "public" | "friends only" | "host only") {
            continue;
        }
        *p.visibility.entry(status.clone()).or_default() += 1;
        let user = if id.is_empty() { key.as_str() } else { id };
        if !user.is_empty() {
            p.active.insert(user.into(), status);
        }
        if matches!(
            val("hostTier").to_lowercase().as_str(),
            "admin" | "operator"
        ) {
            continue;
        }
        let bucket = match gender.as_str() {
            "woman" | "female" => "female",
            "man" | "male" => "male",
            _ => "other",
        };
        *p.genders.entry(bucket.into()).or_default() += 1;
    }
    Ok(p)
}
fn admin_profiles(group: Option<&str>) -> Document {
    doc! {"workspaceGroupId":group,"userId":{"$type":"string","$ne":""},"$or":[{"hostTier":"Admin"},{"userId":{"$in":["admin-demo-ava","admin-demo-noel"]}}]}
}
pub async fn has_admin_profiles(db: &Database, group: Option<&str>) -> Result<bool> {
    Ok(db
        .collection::<Document>("users")
        .find_one(admin_profiles(group))
        .projection(doc! {"_id":1})
        .await?
        .is_some())
}
pub async fn refresh_admin_profiles(
    db: &Database,
    group: Option<&str>,
    jobs: i32,
    metrics: i32,
) -> Result<()> {
    let filter = doc! {"$and":[admin_profiles(group),{"$or":[{"activities.adminJobs":{"$ne":jobs}},{"activities.adminMetrics":{"$ne":metrics}}]}]};
    // Preserve concurrent writes to the other counters, including when activities started as null.
    db.collection::<Document>("users").update_many(filter,vec![doc!{"$set":{"activities":{"$mergeObjects":["$activities",{"adminJobs":jobs,"adminMetrics":metrics}]}}}]).await?;
    Ok(())
}
