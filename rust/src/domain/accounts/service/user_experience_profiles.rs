use super::home_user_profile::{rows, text};
use mongodb::{
    Database,
    bson::{Document, doc},
};
use serde_json::{Value, json};
pub async fn experiences(db: &Database, id: &str) -> mongodb::error::Result<Vec<Value>> {
    let profile = db
        .collection::<Document>("userExperienceProfiles")
        .find_one(doc! {"userId":id})
        .await?
        .unwrap_or_default();
    Ok(normalize_entries(&profile))
}
pub(super) fn normalize_entries(profile: &Document) -> Vec<Value> {
    rows(profile, "entries")
        .map(|item| {
            let mut value = json!({});
            for k in [
                "id",
                "type",
                "title",
                "org",
                "city",
                "dateFrom",
                "dateTo",
                "description",
            ] {
                value[k] = text(item, k).into()
            }
            if value["id"] == "" {
                value["id"] = text(item, "_id").into()
            }
            if !matches!(
                text(item, "type"),
                "School" | "Online Session" | "Additional Project"
            ) {
                value["type"] = "Workspace".into()
            }
            if value["dateTo"] == "" {
                value["dateTo"] = "Present".into()
            }
            value
        })
        .collect()
}
pub async fn save(
    db: &Database,
    u: &Document,
    request: &Document,
) -> mongodb::error::Result<Vec<Value>> {
    let mut entries = normalize_entries(request);
    for row in &mut entries {
        if row["id"] == "" {
            row["id"] = format!("exp-{}", uuid::Uuid::new_v4()).into()
        }
    }
    let now = myscoutee_base::common::iso(time::OffsetDateTime::now_utc());
    db.collection::<Document>("userExperienceProfiles")
        .update_one(
            doc! {"userId":u.get("userId")},
            doc! {"$set":{"entries":mongodb::bson::to_bson(&entries)?,"updatedAtIso":now}},
        )
        .upsert(true)
        .await?;
    crate::domain::affinity::service::affinity_recompute_task::user_changed(db, u).await?;
    Ok(entries)
}
