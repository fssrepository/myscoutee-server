use futures_util::TryStreamExt;
use mongodb::bson::{Bson, Document, doc};
use myscoutee_base::{
    common::bootstrap::Error, domain::accounts::service::deleted_account_purge::PurgeContext,
};

pub async fn purge_idea_posts(pc: &PurgeContext) -> Result<(), Error> {
    let user = &pc.job.user_id;
    let c = pc.db.collection::<Document>("ideaPosts");
    let posts = c
        .find(doc! {"$or":[{"createdUser":user},{"updatedUser":user},{"trashedByUserId":user}]})
        .await?
        .try_collect::<Vec<_>>()
        .await?;
    let mut ids = vec![];
    for post in posts {
        ids.push(post.get("_id").ok_or("missing idea post id")?.clone());
        if let Some(storage) = pc.storage() {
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
