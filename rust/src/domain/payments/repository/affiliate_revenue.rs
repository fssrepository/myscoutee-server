use crate::domain::payments::service::payment_euro::number;
use mongodb::{
    Database,
    bson::{Document, doc},
    error::{Error, Result},
};
use uuid::Uuid;

async fn complete(db: &Database, owner: &str, op: &Document) -> Result<()> {
    let invalid = |_| Error::custom("invalid pending contribution");
    let next = op.get_document("next").map_err(invalid)?;
    let id = next.get_str("_id").map_err(invalid)?;
    let mut delta = op.get_document("delta").map_err(invalid)?.clone();
    let operation = op.get_str("id").map_err(invalid)?;
    // A delayed helper cannot replace a newer contribution or apply this delta twice.
    db.collection::<Document>("affiliatePaymentContributions").update_one(doc!{"_id":id},
 vec![doc!{"$replaceWith":{"$cond":[{"$lte":[{"$ifNull":["$version",-1_i64]},number(next,"version")]},{"$literal":next.clone()},"$$ROOT"]}}]).upsert(true).await?;
    delta.insert("revision", 1_i64);
    db.collection::<Document>("affiliatePartners")
        .update_one(
            doc! {"_id":owner,"pending.id":operation},
            doc! {"$inc":delta,"$unset":{"pending":""}},
        )
        .await?;
    Ok(())
}

pub struct Contribution<'a> {
    pub owner: &'a str,
    pub payment_id: &'a str,
    pub version: i64,
    pub currency: &'a str,
    pub gross: i64,
    pub refunded: i64,
    pub bookings: i64,
}

pub async fn record(db: &Database, c: Contribution<'_>) -> Result<()> {
    let Contribution {
        owner,
        payment_id,
        version,
        currency,
        gross,
        refunded,
        bookings,
    } = c;
    let partners = db.collection::<Document>("affiliatePartners");
    let pk = doc! {"_id":owner};
    partners
        .update_one(pk.clone(), doc! {"$setOnInsert":{"revision":0_i64}})
        .upsert(true)
        .await?;
    let id = format!("{owner}:{payment_id}");
    for _ in 0..20 {
        let partner = partners
            .find_one(pk.clone())
            .await?
            .ok_or_else(|| Error::custom("missing affiliate partner"))?;
        if let Ok(pending) = partner.get_document("pending") {
            complete(db, owner, pending).await?;
            continue;
        }
        let previous = db
            .collection::<Document>("affiliatePaymentContributions")
            .find_one(doc! {"_id":&id})
            .await?;
        if previous
            .as_ref()
            .is_some_and(|p| number(p, "version") >= version)
        {
            let current = partners
                .find_one(pk.clone())
                .await?
                .ok_or_else(|| Error::custom("missing affiliate partner"))?;
            if let Ok(pending) = current.get_document("pending") {
                complete(db, owner, pending).await?;
                continue;
            }
            return Ok(());
        }
        if previous
            .as_ref()
            .is_some_and(|p| p.get_str("currency") != Ok(currency))
        {
            return Err(Error::custom("affiliate payment currency changed"));
        }
        let prev = previous.unwrap_or_default();
        let purchases = i64::from(gross > 0);
        let next = doc! {"_id":&id,"ownerUserId":owner,"version":version,"currency":currency,"gross":gross,"refunded":refunded,"bookings":bookings,"purchases":purchases};
        let g = gross - number(&prev, "gross");
        let r = refunded - number(&prev, "refunded");
        let delta = doc! {format!("totals.{currency}.grossMinor"):g,format!("totals.{currency}.refundedMinor"):r,format!("totals.{currency}.netMinor"):g-r,"eventBookings":bookings-number(&prev,"bookings"),"purchases":purchases-number(&prev,"purchases")};
        let op = doc! {"id":Uuid::new_v4().to_string(),"next":next,"delta":delta};
        let result = partners
            .update_one(
                doc! {"_id":owner,"revision":number(&partner,"revision"),"pending":null},
                doc! {"$set":{"pending":op.clone()}},
            )
            .await?;
        if result.modified_count == 1 {
            return complete(db, owner, &op).await;
        }
    }
    Err(Error::custom("affiliate payment still pending"))
}
