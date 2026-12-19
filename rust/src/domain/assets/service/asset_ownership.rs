use mongodb::{
    Database,
    bson::{Document, doc},
    error::Result,
};
use myscoutee_base::common::mongo_id;

pub async fn shared_asset(db: &Database, id: &str) -> Result<Option<Document>> {
    let assets = db.collection::<Document>("assets");
    let projection = doc! {"assetId":1,"type":1,"city":1,"title":1,"details":1,"subtitle":1,"ownerUserId":1,"imageUrl":1,"sourceLink":1};
    for filter in [doc! {"_id":mongo_id::value(id)}, doc! {"assetId":id}] {
        if let Some(row) = assets
            .find_one(filter)
            .projection(projection.clone())
            .await?
        {
            return Ok(Some(row));
        }
    }
    Ok(None)
}

pub async fn find_by_id_or_asset_id(db: &Database, id: &str) -> Result<Option<Document>> {
    db.collection::<Document>("assets")
        .find_one(doc! {"$or":[{"_id":mongo_id::value(id)},{"assetId":id}]})
        .projection(doc! {"title":1,"ownerUserId":1})
        .await
}

use futures_util::TryStreamExt;

pub async fn find_by_owners_and_ids(
    db: &Database,
    viewers: &[String],
    ids: &[String],
) -> Result<Vec<Document>> {
    if ids.is_empty() || viewers.is_empty() {
        return Ok(vec![]);
    }
    db.collection::<Document>("assets").find(doc!{"ownerUserId":{"$in":viewers.to_vec()},"assetId":{"$in":ids.to_vec()}})
 .projection(doc!{"ownerUserId":1,"assetId":1,"capacityTotal":1,"requests.id":1,"requests._id":1,"requests.userId":1,"requests.status":1,"requests.booking.eventId":1,"requests.booking.subEventId":1}).await?.try_collect().await
}
