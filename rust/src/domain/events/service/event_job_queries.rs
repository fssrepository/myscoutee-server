pub(super) use crate::domain::platform::service::job_group_scope::workspace_criteria as event_workspace_criteria;
use mongodb::{
    Database,
    bson::{Document, doc},
    error::Result,
};

// Apply the event owner's workspace before any job-specific sorting or limits.
pub(super) async fn event_owned(
    db: &Database,
    group: Option<&str>,
    field: &str,
) -> Result<Vec<Document>> {
    let scope = event_workspace_criteria(db, group).await?;
    Ok(event_owner_filter(field, &scope))
}

pub(super) fn event_owner_filter(field: &str, scope: &Document) -> Vec<Document> {
    vec![
        doc! {"$lookup":{"from":"events","localField":field,"foreignField":"sourceId","as":"__jobOwner","pipeline":[{"$project":{"workspaceGroupId":1,"_id":0}}]}},
        doc! {"$match":{"__jobOwner.0":{"$exists":true},"__jobOwner.workspaceGroupId":scope}},
        doc! {"$unset":"__jobOwner"},
    ]
}
