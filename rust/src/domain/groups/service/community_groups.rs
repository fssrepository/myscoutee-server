use futures_util::{TryStreamExt, future::BoxFuture};
use mongodb::{
    Database,
    bson::{Document, doc},
};
use myscoutee_base::domain::accounts::{Groups, Profiles};
use std::collections::HashMap;

use crate::domain::groups::api::base_groups::BASE_IDS;

// A selector entry requires both a group profile and accepted membership.
pub fn memberships(
    db: Database,
    profiles: Profiles,
) -> BoxFuture<'static, mongodb::error::Result<Groups>> {
    Box::pin(async move {
        let mut types = HashMap::new();
        let mut groups=db.collection::<Document>("communityGroups")
            .find(doc!{"_id":{"$in":BASE_IDS.to_vec()},"lifecycleStatus":{"$ne":"deleted"},"policy.workspace":true})
            .projection(doc!{"groupType":1}).await?;
        while let Some(row) = groups.try_next().await? {
            if let Ok(id) = row.get_str("_id") {
                let kind = match row.get_str("groupType") {
                    Ok("community") => "community",
                    Ok("work") => "work",
                    _ => "dating",
                };
                types.insert(id.to_owned(), kind);
            }
        }
        let mut result = Groups::new();
        let mut matches=db.collection::<Document>("activityMembers")
            .find(doc!{"ownerType":"community","ownerId":{"$in":BASE_IDS.to_vec()},"status":"accepted"})
            .projection(doc!{"ownerId":1,"userId":1}).sort(doc!{"ownerId":1}).await?;
        while let Some(row) = matches.try_next().await? {
            if let (Ok(owner), Ok(user)) = (row.get_str("ownerId"), row.get_str("userId")) {
                if let Some(kind) = types
                    .get(owner)
                    .filter(|_| profiles.contains(&(owner.into(), user.into())))
                {
                    result
                        .entry(user.into())
                        .or_default()
                        .push((*kind).to_owned());
                }
            }
        }
        Ok(result)
    })
}
