use futures_util::TryStreamExt;
use mongodb::bson::{Bson, Document, doc};
use myscoutee_base::{
    common::bootstrap::Error,
    domain::media::{S3Store, Storage},
};

pub async fn purge_idea_posts(
    db: &mongodb::Database,
    user: &str,
    storage: Option<Storage<'_, S3Store>>,
) -> Result<(), Error> {
    let c = db.collection::<Document>("ideaPosts");
    let posts = c
        .find(doc! {"$or":[{"createdUser":user},{"updatedUser":user},{"trashedByUserId":user}]})
        .await?
        .try_collect::<Vec<_>>()
        .await?;
    let mut ids = vec![];
    for post in posts {
        ids.push(post.get("_id").ok_or("missing idea post id")?.clone());
        if let Some(storage) = &storage {
            storage
                .delete(post.get_str("imageUrl").unwrap_or_default())
                .await?;
            for item in post
                .get_array("imageUrls")
                .into_iter()
                .flatten()
                .filter_map(Bson::as_str)
            {
                storage.delete(item).await?
            }
        }
    }
    if !ids.is_empty() {
        c.delete_many(doc! {"_id":{"$in":ids}}).await?;
    }
    Ok(())
}

pub async fn purge_feedback(db: &mongodb::Database, user: &str) -> mongodb::error::Result<()> {
    myscoutee_base::common::delete_by_any_field(
        db,
        "userFeedback",
        user,
        &["userId", "createdUser", "updatedUser"],
    )
    .await
}

pub async fn purge_reports(db: &mongodb::Database, user: &str) -> mongodb::error::Result<()> {
    myscoutee_base::common::delete_by_any_field(
        db,
        "userReports",
        user,
        &["userId", "targetUserId", "createdUser", "updatedUser"],
    )
    .await
}

pub async fn purge_feed_views(db: &mongodb::Database, user: &str) -> mongodb::error::Result<()> {
    myscoutee_base::common::delete_by_any_field(db, "photoFeedViews", user, &["userId"]).await
}

pub async fn purge_share_tokens(db: &mongodb::Database, user: &str) -> mongodb::error::Result<()> {
    myscoutee_base::common::delete_by_any_field(db, "shareTokens", user, &["ownerUserId"]).await
}
