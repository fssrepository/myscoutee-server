use mongodb::{
    Database,
    bson::{Document, doc},
    error::Result,
};

pub async fn has_positive_campaign_rating(
    db: &Database,
    id: &str,
    viewer: &str,
    organizer: &str,
) -> Result<bool> {
    Ok(db.collection::<Document>("userRates").count_documents(doc!{"campaignId":id,"ownerUserId":viewer,"relatedUserId":organizer,"scoreGiven":{"$gt":0}}).limit(1).await?>0)
}
