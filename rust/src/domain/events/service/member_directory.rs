use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
    error::Result,
};
use std::collections::HashMap;

pub async fn members_by_owners(db: &Database, kind: &str, ids: &[String]) -> Result<Vec<Document>> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    db.collection::<Document>("activityMembers")
        .find(doc! {"ownerType":kind,"ownerId":{"$in":ids.to_vec()}})
        .projection(doc! {"ownerType":1,"ownerId":1,"userId":1,"status":1})
        .await?
        .try_collect()
        .await
}

use super::activities_members::text;
use crate::common::dto::shared_dtos::PricingConfig;
pub async fn vip_pricing_offer(
    db: &Database,
    source: &str,
    uid: &str,
) -> Result<Option<PricingConfig>> {
    let Some(member)=db.collection::<Document>("activityMembers").find_one(doc!{"ownerType":"event","ownerId":source,"userId":uid,"eventVipInvitation":true,"status":{"$in":["pending","accepted"]}})
 .projection(doc!{"eventVipOfferedPricing":1,"status":1,"requestKind":1,"eventVipAcceptedAtIso":1}).await? else{return Ok(None)};
    if text(&member, "eventVipAcceptedAtIso").is_empty()
        && (text(&member, "status") != "pending" || text(&member, "requestKind") != "invite")
    {
        return Ok(None);
    }
    let Ok(offer) = member.get_document("eventVipOfferedPricing") else {
        return Ok(None);
    };
    let cfg: PricingConfig = mongodb::bson::from_document(offer.clone())?;
    Ok((cfg.enabled != Some(false)
        && cfg
            .audience
            .as_ref()
            .is_some_and(|a| a.enabled == Some(true) && a.vip_price.is_some()))
    .then_some(cfg))
}

pub(super) async fn profiles(
    db: &Database,
    ids: Vec<String>,
    mut fields: Document,
) -> Result<HashMap<String, Document>> {
    let mut profiles = HashMap::new();
    if !ids.is_empty() {
        if !fields.is_empty() {
            fields.insert("userId", 1);
        }
        let mut rows = db
            .collection::<Document>("users")
            .find(doc! {"userId":{"$in":ids}})
            .projection(fields)
            .await?;
        while let Some(row) = rows.try_next().await? {
            profiles
                .entry(text(&row, "userId").to_owned())
                .or_insert(row);
        }
    }
    Ok(profiles)
}
