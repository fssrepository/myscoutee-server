use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
};
use myscoutee_base::common::distinct_ids;
use std::collections::HashMap;

// Resolve user IDs and emails together, preferring the ID when both match.
pub async fn other_admins(
    db: &Database,
    demo: bool,
    configured: Vec<String>,
    actor: &str,
) -> mongodb::error::Result<Vec<String>> {
    let mut ids = Vec::new();
    if demo {
        ids.extend(["admin-demo-ava".to_owned(), "admin-demo-noel".to_owned()]);
    } else if !configured.is_empty() {
        let emails: Vec<_> = configured
            .iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .collect();
        let mut cursor = db
            .collection::<Document>("users")
            .find(doc! {"$or":[{"userId":{"$in":&configured}},{"email":{"$in":&emails}}]})
            .projection(doc! {"userId":1,"email":1,"profileStatus":1,"_id":0})
            .await?;
        let mut by_id = HashMap::new();
        let mut by_email = HashMap::new();
        while let Some(row) = cursor.try_next().await? {
            let id = row.get_str("userId").unwrap_or_default().trim().to_owned();
            let email = row
                .get_str("email")
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase();
            let allowed = !matches!(
                row.get_str("profileStatus")
                    .unwrap_or_default()
                    .trim()
                    .to_ascii_lowercase()
                    .as_str(),
                "blocked" | "inactive" | "deleted"
            );
            by_email.entry(email).or_insert_with(|| id.clone());
            by_id.insert(id, allowed);
        }
        for (value, email) in configured.into_iter().zip(emails) {
            let key = value.trim();
            let user = if by_id.contains_key(key) {
                key
            } else {
                by_email.get(&email).map(String::as_str).unwrap_or(key)
            };
            if by_id.get(user) != Some(&false) {
                ids.push(user.to_owned());
            }
        }
    }
    Ok(distinct_ids(
        ids.iter().map(String::as_str).filter(|&id| id != actor),
    ))
}
