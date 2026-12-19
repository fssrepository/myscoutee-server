use super::payment_euro::{number, summary};
use mongodb::{
    Database,
    bson::{Document, doc},
    error::Result,
    options::ReturnDocument,
};
use myscoutee_base::common::{iso, mongo_id};
use serde_json::{Value, json};
use time::OffsetDateTime;
use uuid::Uuid;

pub async fn affiliate_code(db: &Database, owner: &str) -> Result<String> {
    let link=db.collection::<Document>("affiliateLinks").find_one_and_update(doc!{"_id":mongo_id::value(owner)},
  doc!{"$setOnInsert":{"code":Uuid::new_v4().to_string(),"createdAtIso":iso(OffsetDateTime::now_utc())}})
  .upsert(true).return_document(ReturnDocument::After).await?.unwrap_or_default();
    Ok(link.get_str("code").unwrap_or_default().to_owned())
}

pub async fn affiliate_summary(db: &Database, owner: &str) -> Result<Value> {
    let code = affiliate_code(db, owner).await?;
    let registered = db
        .collection::<Document>("affiliateRegistrations")
        .count_documents(doc! {"referrerUserId":owner})
        .await?;
    let partner = db
        .collection::<Document>("affiliatePartners")
        .find_one(doc! {"_id":owner})
        .projection(doc! {"totals":1,"purchases":1,"eventBookings":1})
        .await?
        .unwrap_or_default();
    let mut currencies = json!({});
    if let Ok(totals) = partner.get_document("totals") {
        for (key, value) in totals {
            if let Some(row) = value.as_document() {
                currencies[key] = json!({"gross":number(row,"grossMinor") as f64/100.0,"refunded":number(row,"refundedMinor") as f64/100.0,"net":number(row,"netMinor") as f64/100.0});
            }
        }
    }
    let euro = summary(db, owner, true).await?;
    Ok(
        json!({"url":format!("/entry?affiliate={}",code),"registered":registered,
  "revenue":{"currencies":currencies,"purchases":number(&partner,"purchases"),"eventBookings":number(&partner,"eventBookings"),"euroSummary":euro}}),
    )
}
