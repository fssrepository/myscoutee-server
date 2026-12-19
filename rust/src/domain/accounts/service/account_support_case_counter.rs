use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
};
use myscoutee_base::{
    common::bootstrap::Error,
    domain::chat::{ChatDirectory, Directory, mapper::chat::text},
};
use std::collections::BTreeMap;
pub async fn refresh(db: &Database) -> Result<(), Error> {
    let users = db.collection::<Document>("users");
    let mut rows=users.find(doc!{"$or":[{"hostTier":"Admin"},{"userId":{"$in":["admin-demo-ava","admin-demo-noel"]}}]}).projection(doc!{"userId":1,"workspaceGroupId":1}).await?;
    let mut by_base: BTreeMap<String, Vec<String>> = BTreeMap::new();
    while let Some(row) = rows.try_next().await? {
        let id = text(&row, "userId");
        if !id.is_empty() {
            by_base
                .entry(text(&row, "workspaceGroupId").into())
                .or_default()
                .push(id.into());
        }
    }
    for (base, ids) in by_base {
        let counts = Directory(db).support_case_counts(&base).await?;
        let mut fields = Document::new();
        let mut total = 0;
        for state in ["pending", "warned", "picked", "solved", "blocked"] {
            let n = counts.get(state).copied().unwrap_or_default();
            fields.insert(format!("activities.chat.supportCases.{state}"), n);
            total += n;
        }
        fields.insert("activities.chat.supportCases.all", total);
        users
            .update_many(doc! {"userId":{"$in":ids}}, doc! {"$set":fields})
            .await?;
    }
    Ok(())
}
