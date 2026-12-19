use mongodb::{
    Database,
    bson::{Document, doc, oid::ObjectId},
};
use myscoutee_base::common::iso;
use time::OffsetDateTime;

pub(super) fn submission(id: ObjectId, user: &str, key: &str) -> Document {
    let now = iso(OffsetDateTime::now_utc());
    doc! {"_id":id,"syncKey":key,"userId":user,"createdDate":&now,"updatedDate":now,"createdUser":user,"updatedUser":user}
}

pub async fn submit(
    db: &Database,
    user: &str,
    category: &str,
    subject: &str,
    details: &str,
) -> mongodb::error::Result<String> {
    let id = ObjectId::new();
    let mut row = submission(id, user, &uuid::Uuid::new_v4().to_string());
    row.extend(doc! {"category":category,"subject":subject,"details":details});
    db.collection::<Document>("userFeedback")
        .insert_one(row)
        .await?;
    Ok(id.to_hex())
}
