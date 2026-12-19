use crate::domain::groups::api::base_groups::BASE_IDS;
use crate::domain::groups::service::group_directory::workspaces;
use mongodb::{
    Database,
    bson::{Document, doc},
};
pub async fn job_group(
    db: &Database,
    u: &Document,
) -> mongodb::error::Result<Option<&'static str>> {
    let id = u.get_str("workspaceGroupId").unwrap_or_default();
    if id.is_empty() {
        return Ok(None);
    }
    if let Some(base) = BASE_IDS.iter().find(|v| **v == id) {
        return Ok(Some(base));
    }
    let spaces = workspaces(db, Some(&[id.to_owned()])).await?;
    let base = spaces.get(id).and_then(|space| space.base_id.as_deref());
    Ok(BASE_IDS.iter().copied().find(|&v| Some(v) == base))
}

pub async fn workspace_base_ids(
    db: &Database,
) -> mongodb::error::Result<std::collections::HashMap<String, String>> {
    Ok(workspaces(db, None)
        .await?
        .into_iter()
        .filter_map(|(id, space)| space.base_id.map(|base| (id, base)))
        .collect())
}

pub async fn event_job_group(
    db: &Database,
    id: &str,
) -> mongodb::error::Result<Option<&'static str>> {
    owned_job_group(db, "events", doc! {"sourceId":id}).await
}
pub async fn asset_job_group(
    db: &Database,
    id: &str,
) -> mongodb::error::Result<Option<&'static str>> {
    owned_job_group(db, "assets", doc! {"assetId":id}).await
}
async fn owned_job_group(
    db: &Database,
    collection: &str,
    filter: Document,
) -> mongodb::error::Result<Option<&'static str>> {
    let Some(record) = db
        .collection::<Document>(collection)
        .find_one(filter)
        .projection(doc! {"workspaceGroupId":1,"ownerUserId":1,"creatorUserId":1})
        .await?
    else {
        return Ok(None);
    };
    if record.get_str("workspaceGroupId").is_ok() {
        return job_group(db, &record).await;
    }
    let Ok(owner) = record
        .get_str("ownerUserId")
        .or_else(|_| record.get_str("creatorUserId"))
    else {
        return Ok(None);
    };
    let Some(user) = db
        .collection::<Document>("users")
        .find_one(doc! {"userId":owner})
        .projection(doc! {"workspaceGroupId":1})
        .await?
    else {
        return Ok(None);
    };
    job_group(db, &user).await
}

pub async fn workspace_criteria(
    db: &Database,
    group: Option<&str>,
) -> mongodb::error::Result<Document> {
    let ids: Vec<String> = workspace_base_ids(db)
        .await?
        .into_iter()
        .filter_map(|(id, owner)| group.is_none_or(|g| g == owner).then_some(id))
        .collect();
    let scope = if group.is_some() {
        doc! {"$in":ids}
    } else {
        doc! {"$nin":ids}
    };
    Ok(scope)
}
