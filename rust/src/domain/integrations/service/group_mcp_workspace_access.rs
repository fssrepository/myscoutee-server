use axum::http::StatusCode;
use futures_util::future::BoxFuture;
use mongodb::{
    Database,
    bson::{Document, doc},
};
use myscoutee_base::common::mongo_id;

pub fn workspace(
    db: Database,
    owner: String,
    account: String,
    group: String,
) -> BoxFuture<'static, Result<String, StatusCode>> {
    Box::pin(async move {
        let failed = |_| StatusCode::INTERNAL_SERVER_ERROR;
        let row = db
            .collection::<Document>("communityGroups")
            .find_one(doc! {"_id":mongo_id::value(&group)})
            .projection(doc! {"name":1,"lifecycleStatus":1,"policy.workspace":1})
            .await
            .map_err(failed)?
            .ok_or(StatusCode::NOT_FOUND)?;
        if row.get_str("lifecycleStatus").ok() == Some("deleted")
            || row
                .get_document("policy")
                .and_then(|p| p.get_bool("workspace"))
                .ok()
                != Some(true)
        {
            return Err(StatusCode::FORBIDDEN);
        }
        db.collection::<Document>("activityMembers").find_one(doc!{"ownerType":"community","ownerId":&group,"userId":&account,"status":"accepted"})
  .projection(doc!{"_id":1}).await.map_err(failed)?.ok_or(StatusCode::FORBIDDEN)?;
        let profile = db
            .collection::<Document>("users")
            .find_one(doc! {"workspaceGroupId":group,"accountUserId":account})
            .projection(doc! {"userId":1})
            .await
            .map_err(failed)?
            .ok_or(StatusCode::CONFLICT)?;
        if profile.get_str("userId").ok() != Some(&owner) {
            return Err(StatusCode::BAD_REQUEST);
        }
        Ok(row.get_str("name").unwrap_or_default().into())
    })
}
