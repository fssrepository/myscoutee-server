use crate::domain::groups::api::base_groups::BASE_IDS;
use futures_util::{TryStreamExt, future::BoxFuture};
use mongodb::{
    Database,
    bson::{Document, doc},
};
use myscoutee_base::{common::bootstrap::Error, domain::notifications::Workspace};
use std::collections::HashMap;

pub fn notification_workspaces<'a>(
    db: &'a Database,
    ids: &'a [String],
) -> BoxFuture<'a, Result<HashMap<String, Workspace>, Error>> {
    Box::pin(async move { Ok(workspaces(db, Some(ids)).await?) })
}

// The job directory uses all workspaces. Delivery only needs the addressed workspaces.
pub async fn workspaces(
    db: &Database,
    ids: Option<&[String]>,
) -> mongodb::error::Result<HashMap<String, Workspace>> {
    let (filter, projection) = match ids {
        Some(ids) => (doc! {"_id":{"$in":ids}}, doc! {"groupType":1,"name":1}),
        None => (
            doc! {"groupType":{"$in":["work","community"]}},
            doc! {"groupType":1},
        ),
    };
    let mut result = HashMap::new();
    for &id in BASE_IDS {
        if ids.is_none_or(|ids| ids.iter().any(|key| key == id)) {
            result.insert(
                id.to_owned(),
                Workspace {
                    base_id: Some(id.to_owned()),
                    name: String::new(),
                },
            );
        }
    }
    let mut rows = db
        .collection::<Document>("communityGroups")
        .find(filter)
        .projection(projection)
        .await?;
    while let Some(row) = rows.try_next().await? {
        let Ok(id) = row.get_str("_id") else { continue };
        let space = result.entry(id.to_owned()).or_default();
        space.name = row.get_str("name").unwrap_or_default().into();
        if let Some(base) = crate::domain::groups::api::base_groups::base_id(
            row.get_str("groupType").unwrap_or_default(),
        ) {
            space.base_id = Some(base.to_owned());
        }
    }
    Ok(result)
}
