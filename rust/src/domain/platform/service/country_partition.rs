use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
    error::Result,
};
pub async fn supported_countries(db: &Database) -> Result<Vec<Document>> {
    db.collection::<Document>("countryPartitions")
        .find(doc! {"geometry":{"$ne":null},"partitionKey":{"$nin":[null,""]}})
        .sort(doc! {"countryCode":1})
        .projection(doc! {"_id":0,"countryCode":1,"countryName":1})
        .await?
        .try_collect()
        .await
}
