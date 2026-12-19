use crate::domain::payments::repository::event_checkout_basket_items::ITEMS;
use mongodb::{
    Database, IndexModel,
    bson::{Document, doc},
    error::Result,
    options::IndexOptions,
};
pub async fn ensure_basket_indexes(db: &Database) -> Result<()> {
    db.collection::<Document>(ITEMS)
        .create_indexes([
            IndexModel::builder()
                .keys(doc! {"userId":1,"sourceId":1,"status":1,"updatedAtIso":-1})
                .options(
                    IndexOptions::builder()
                        .name("checkout_basket_user_source_status".to_owned())
                        .build(),
                )
                .build(),
            IndexModel::builder()
                .keys(doc! {"userId":1,"sourceId":1,"status":1,"resultState":1,"updatedAtIso":-1})
                .options(
                    IndexOptions::builder()
                        .name("checkout_basket_user_source_result_status".to_owned())
                        .build(),
                )
                .build(),
            IndexModel::builder()
                .keys(doc! {"expiresAtIso":1,"status":1})
                .options(
                    IndexOptions::builder()
                        .name("checkout_basket_expiry_status".to_owned())
                        .build(),
                )
                .build(),
            IndexModel::builder()
                .keys(doc! {"itemId":1})
                .options(
                    IndexOptions::builder()
                        .name("checkout_basket_item_id".to_owned())
                        .sparse(true)
                        .build(),
                )
                .build(),
            IndexModel::builder()
                .keys(doc! {"userId":1,"sourceId":1,"itemId":1})
                .options(
                    IndexOptions::builder()
                        .name("checkout_basket_active_user_source_item".to_owned())
                        .unique(true)
                        .partial_filter_expression(doc! {"reservationActive":true})
                        .build(),
                )
                .build(),
        ])
        .await?;
    Ok(())
}
