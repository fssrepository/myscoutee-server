use mongodb::{
    Database,
    bson::{Document, doc},
    error::Result,
};
use myscoutee_base::common::mongo_id;

pub async fn announcement(db: &Database, id: &str) -> Result<Option<Document>> {
    db.collection::<Document>("communityAnnouncements")
        .find_one(doc! {"_id":mongo_id::value(id)})
        .projection(doc! {"communityId":1,"status":1})
        .await
}
