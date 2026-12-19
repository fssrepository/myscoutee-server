use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
    error::Result,
};

pub async fn resources_for_owners(
    db: &Database,
    viewers: &[String],
    ids: &[String],
) -> Result<Vec<Document>> {
    if ids.is_empty() || viewers.is_empty() {
        return Ok(vec![]);
    }
    db.collection::<Document>("activityResources").find(doc!{"ownerId":{"$in":ids.to_vec()},"assetOwnerUserId":{"$in":viewers.to_vec()},"status":{"$ne":"D"}})
 .projection(doc!{"ownerId":1,"subEventId":1,"recordId":1,"assetOwnerUserId":1,"assetAssignmentIds":1,"assetSettingsByType":1,"supplyContributionEntriesByAssetId":1}).await?.try_collect().await
}

pub async fn stages_for_owners(db: &Database, ids: &[String]) -> Result<Vec<Document>> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    db.collection::<Document>("activitySubEventStageRuntime")
        .find(doc! {"ownerId":{"$in":ids.to_vec()},"status":{"$ne":"D"}})
        .projection(doc! {"ownerId":1,"subEventId":1,"groupsCount":1})
        .await?
        .try_collect()
        .await
}
