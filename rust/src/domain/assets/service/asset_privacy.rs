use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
};
use myscoutee_base::{
    common::bootstrap::Error, domain::accounts::service::deleted_account_purge::PurgeContext,
};

pub async fn purge_owned_media(pc: &mut PurgeContext) -> Result<Vec<String>, Error> {
    let rows = pc
        .db
        .collection::<Document>("assets")
        .find(doc! {"ownerUserId":&pc.job.user_id})
        .projection(doc! {"assetId":1,"imageUrl":1})
        .await?
        .try_collect::<Vec<_>>()
        .await?;
    let ids = rows
        .iter()
        .filter_map(|row| {
            row.get_str("assetId")
                .ok()
                .filter(|id| !id.is_empty())
                .map(str::to_owned)
        })
        .collect::<Vec<_>>();
    pc.remember_owned(&[], &ids).await?;
    delete_asset_media(pc.storage(), rows).await?;
    Ok(ids)
}
pub async fn delete_asset_media(
    storage: Option<
        myscoutee_base::domain::media::Storage<'_, myscoutee_base::domain::media::S3Store>,
    >,
    rows: Vec<Document>,
) -> Result<(), Error> {
    if let Some(storage) = storage {
        for row in rows {
            storage
                .delete(row.get_str("imageUrl").unwrap_or_default())
                .await?
        }
    }
    Ok(())
}
pub async fn delete_owned_records(
    db: &Database,
    user: &str,
    ids: Vec<String>,
) -> Result<(), Error> {
    if !ids.is_empty() {
        db.collection::<Document>("assets")
            .delete_many(doc! {"assetId":{"$in":ids},"ownerUserId":user})
            .await?;
    }
    Ok(())
}
pub async fn purge_requests(db: &Database, user: &str) -> Result<(), Error> {
    db.collection::<Document>("assets")
        .update_many(
            doc! {"requests.userId":user},
            doc! {"$pull":{"requests":{"userId":user}}},
        )
        .await?;
    Ok(())
}
