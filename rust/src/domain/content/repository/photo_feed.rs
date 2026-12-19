use crate::domain::content::dto::photo_feed_dtos::FeedCursor;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
    error::Result,
    options::{UpdateOneModel, WriteModel},
};
use myscoutee_base::{common::iso, domain::accounts::count};
use time::OffsetDateTime;
pub const POSTS: &str = "photoFeedPosts";
fn visible(viewer: &Document, status: &str) -> Document {
    let mut filter = doc! {"deleted":{"$ne":true},"workspaceGroupId":viewer.get("workspaceGroupId"),"moderationStatus":status,"creatorUserId":viewer.get("userId")};
    if matches!(status, "public" | "seen") {
        filter.insert("moderationStatus", "accepted");
        filter.insert("creatorUserId", doc! {"$ne":viewer.get("userId")});
    }
    filter
}
fn filter_seen(p: &mut Vec<Document>, viewer: &Document, status: &str) {
    if !matches!(status, "public" | "seen") {
        return;
    }
    p.push(doc!{"$lookup":{"from":"photoFeedViews","localField":"_id","foreignField":"postId","pipeline":[{"$match":{"userId":viewer.get("userId")}},{"$project":{"_id":1}}],"as":"viewerSeen"}});
    p.push(doc! {"$match":{"viewerSeen.0":{"$exists":status=="seen"}}});
}
pub async fn count_feed(db: &Database, viewer: &Document, status: &str) -> Result<i64> {
    let mut p = vec![
        doc! {"$match":visible(viewer,status)},
        doc! {"$project":{"_id":1}},
    ];
    filter_seen(&mut p, viewer, status);
    p.push(doc! {"$count":"total"});
    let mut cursor = db.collection::<Document>(POSTS).aggregate(p).await?;
    Ok(cursor
        .try_next()
        .await?
        .map(|v| count(&v, "total"))
        .unwrap_or_default())
}
pub async fn mark_seen(db: &Database, viewer: &Document, ids: &[String]) -> Result<()> {
    let mut filter = visible(viewer, "public");
    filter.insert("_id", doc! {"$in":ids});
    let mut c = db
        .collection::<Document>(POSTS)
        .find(filter)
        .projection(doc! {"_id":1})
        .await?;
    let uid = viewer.get_str("userId").unwrap_or_default();
    let stamp = iso(OffsetDateTime::now_utc());
    let ns = db.collection::<Document>("photoFeedViews").namespace();
    let mut writes: Vec<WriteModel> = vec![];
    while let Some(row) = c.try_next().await? {
        let Ok(id) = row.get_str("_id") else { continue };
        writes.push(
            UpdateOneModel::builder()
                .namespace(ns.clone())
                .filter(doc! {"_id":format!("{uid}:{id}")})
                .update(doc! {"$setOnInsert":{"userId":uid,"postId":id,"seenAtIso":&stamp}})
                .upsert(true)
                .build()
                .into(),
        );
    }
    if !writes.is_empty() {
        db.client().bulk_write(writes).ordered(false).await?;
    }
    Ok(())
}
pub async fn page(
    db: &Database,
    viewer: &Document,
    status: &str,
    (lat, lon): (f64, f64),
    cursor: Option<FeedCursor>,
    limit: i32,
) -> Result<Vec<Document>> {
    let mut p = vec![
        doc! {"$geoNear":{"near":{"type":"Point","coordinates":[lon,lat]},"query":visible(viewer,status),"key":"locationGeo","distanceField":"distanceMeters","spherical":true}},
        doc! {"$set":{"distanceBucket":{"$floor":{"$divide":["$distanceMeters",5000]}}}},
    ];
    if let Some(c) = cursor {
        p.push(doc! {"$match":{"$or":[
          {"distanceBucket":{"$gt":c.bucket}},
          {"distanceBucket":c.bucket,"createdAtIso":{"$lt":&c.created_at_iso}},
          {"distanceBucket":c.bucket,"createdAtIso":&c.created_at_iso,"_id":{"$gt":c.id}}
        ]}});
    }
    filter_seen(&mut p, viewer, status);
    p.extend([
        doc! {"$sort":{"distanceBucket":1,"createdAtIso":-1,"_id":1}},
        doc! {"$limit":limit},
    ]);
    db.collection::<Document>(POSTS)
        .aggregate(p)
        .await?
        .try_collect()
        .await
}
