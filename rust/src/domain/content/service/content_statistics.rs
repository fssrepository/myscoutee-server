use super::super::repository::photo_feed::POSTS;
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
};
use myscoutee_base::domain::accounts::count;
const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;
async fn counters(db: &Database, uid: &str) -> Result<Option<Document>, StatusCode> {
    db.collection::<Document>("users")
        .find_one(doc! {"userId":uid})
        .projection(doc! {"feedCounters":1})
        .await
        .map_err(|_| STORAGE)
}
pub(super) async fn feed_counts(db: &Database, uid: &str) -> Result<Document, StatusCode> {
    let Some(row) = counters(db, uid).await? else {
        return Ok(doc! {"revision":0,"counts":{}});
    };
    let mut value = row
        .get_document("feedCounters")
        .cloned()
        .unwrap_or_else(|_| doc! {"revision":0,"counts":{}});
    value.remove("_class");
    Ok(value)
}
pub(super) async fn project_feed(db: &Database, item: &Document) -> Result<Document, StatusCode> {
    let uid = item.get_str("ownerUserId").map_err(|_| STORAGE)?;
    let filter = doc! {"_id":item.get("sourceId"),"$or":[{"moderationVersion":{"$lte":item.get("version")}},{"moderationVersion":{"$exists":false}}]};
    let fields = doc! {"moderationVersion":item.get("version"),"moderationStatus":item.get("status"),"deleted":item.get_bool("deleted")==Ok(true)};
    db.collection::<Document>(POSTS)
        .update_one(filter, doc! {"$set":fields})
        .await
        .map_err(|_| STORAGE)?;
    for _ in 0..8 {
        let Some(u) = counters(db, uid).await? else {
            return Ok(doc! {"revision":0,"counts":{}});
        };
        let mut cursor = db
            .collection::<Document>(POSTS)
            .aggregate([
                doc! {"$match":{"creatorUserId":uid,"deleted":{"$ne":true}}},
                doc! {"$group":{"_id":"$moderationStatus","n":{"$sum":1}}},
            ])
            .await
            .map_err(|_| STORAGE)?;
        let mut counts = doc! {"accepted":0i64,"under-review":0i64,"rejected":0i64,"blocked":0i64};
        while let Some(row) = cursor.try_next().await.map_err(|_| STORAGE)? {
            if let Ok(status) = row.get_str("_id")
                && counts.contains_key(status)
            {
                counts.insert(status, count(&row, "n"));
            }
        }
        let mut filter = doc! {"userId":uid};
        let mut rev = 0;
        if let Ok(before) = u.get_document("feedCounters") {
            if let Ok(old) = before.get_document("counts")
                && old.len() == counts.len()
                && counts
                    .keys()
                    .all(|k| old.contains_key(k) && count(old, k) == count(&counts, k))
            {
                return Ok(doc! {"revision":count(before,"revision"),"counts":counts});
            }
            filter.insert("feedCounters.revision", before.get("revision"));
            rev = count(before, "revision");
        } else {
            filter.insert("feedCounters", Bson::Null);
        }
        let next = doc! {"revision":rev+1,"counts":counts};
        if db
            .collection::<Document>("users")
            .update_one(filter, doc! {"$set":{"feedCounters":&next}})
            .await
            .map_err(|_| STORAGE)?
            .matched_count
            > 0
        {
            return Ok(next);
        }
    }
    Err(STORAGE)
}
