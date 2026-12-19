use mongodb::{
    Database, IndexModel,
    bson::{Document, doc},
    error::Result,
    options::IndexOptions,
};
pub async fn ensure_indexes(db: &Database) -> Result<()> {
    db.collection::<Document>("campaigns")
        .create_indexes([
            IndexModel::builder()
                .keys(doc! {"workspaceGroupId":1,"status":1,"ownerUserId":1,"updatedAtIso":-1})
                .options(
                    IndexOptions::builder()
                        .name("campaign_workspace_status_owner".to_owned())
                        .build(),
                )
                .build(),
            IndexModel::builder()
                .keys(doc! {"imageUrls":1})
                .options(
                    IndexOptions::builder()
                        .name("campaign_images".to_owned())
                        .build(),
                )
                .build(),
            IndexModel::builder()
                .keys(doc! {"attachments.url":1})
                .options(
                    IndexOptions::builder()
                        .name("campaign_attachments".to_owned())
                        .sparse(true)
                        .build(),
                )
                .build(),
        ])
        .await?;
    Ok(())
}
