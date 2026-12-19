use super::user_feedback::submission;
use mongodb::{
    Database,
    bson::{Document, doc, oid::ObjectId},
    error::{ErrorKind, WriteFailure},
};

pub async fn submit(
    db: &Database,
    user: &str,
    key: &str,
    draft: Document,
) -> mongodb::error::Result<Option<String>> {
    let id = ObjectId::new();
    let mut row = submission(id, user, key);
    row.extend(draft);
    save(db, key, id.to_hex(), row).await
}

pub async fn submit_group(
    db: &Database,
    user: &str,
    group: &str,
    details: &str,
    g: &Document,
) -> mongodb::error::Result<Option<String>> {
    let key = format!(
        "community:{}",
        myscoutee_base::common::name_uuid(&format!("{user}\n{group}\n{details}"))
    );
    let mut row = submission(ObjectId::new(), user, &key);
    let id = uuid::Uuid::new_v4().to_string();
    row.extend(doc!{"_id":&id,"targetUserId":g.get("ownerUserId"),"handle":g.get("name"),"reason":"groups.report","details":details,"sourceType":"community","sourceId":group,"sourceText":g.get("name")});
    save(db, &key, id, row).await
}

async fn save(
    db: &Database,
    key: &str,
    id: String,
    row: Document,
) -> mongodb::error::Result<Option<String>> {
    match db
        .collection::<Document>("userReports")
        .update_one(doc! {"syncKey":key}, doc! {"$setOnInsert":row})
        .upsert(true)
        .await
    {
        Ok(out) => Ok(out.upserted_id.map(|_| id)),
        Err(e) if matches!(e.kind.as_ref(),ErrorKind::Write(WriteFailure::WriteError(w)) if w.code==11000) => {
            Ok(None)
        }
        Err(e) => Err(e),
    }
}
