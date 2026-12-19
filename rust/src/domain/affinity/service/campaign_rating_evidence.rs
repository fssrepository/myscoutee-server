use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
    error::Result,
};
use myscoutee_base::{common::parse_exact_instant, domain::chat::mapper::chat::text};
use serde_json::{Value, json};
use std::collections::HashMap;
use time::OffsetDateTime;
pub struct Rating {
    pub score: f64,
    pub snapshot: Value,
    updated: String,
}
pub async fn evidence(
    db: &Database,
    viewer: &str,
    target: Option<&str>,
    ids: &[String],
) -> Result<(HashMap<String, Rating>, HashMap<String, OffsetDateTime>)> {
    let mut ratings = HashMap::<String, Rating>::new();
    let mut dates = HashMap::<String, OffsetDateTime>::new();
    let filter = if let Some(target) = target {
        doc! {"aggregated":{"$ne":true},"campaignId":{"$ne":null},"$or":[
        {"mode":"single","ownerUserId":viewer,"relatedUserId":target},{"mode":"single","ownerUserId":target,"relatedUserId":viewer},
        {"mode":"pair","relatedUserId":viewer,"secondaryRelatedUserId":target},{"mode":"pair","relatedUserId":target,"secondaryRelatedUserId":viewer}]}
    } else {
        if ids.is_empty() {
            return Ok((ratings, dates));
        }
        doc! {"mode":"single","ownerUserId":viewer,"campaignId":{"$in":ids},"scoreGiven":{"$ne":null}}
    };
    let fields = doc! {"mode":1,"campaignId":1,"ownerUserId":1,"createdDate":1,"updatedDate":1,"scoreGiven":1,"ratingSnapshots":1};
    let mut rows = db
        .collection::<Document>("userRates")
        .find(filter)
        .projection(fields)
        .await?;
    while let Some(r) = rows.try_next().await? {
        let id = text(&r, "campaignId");
        if id.is_empty() {
            continue;
        }
        let updated = text(&r, "updatedDate");
        if target.is_some() {
            let stamp = if updated.is_empty() {
                text(&r, "createdDate")
            } else {
                updated
            };
            if let Some(at) = parse_exact_instant(stamp) {
                dates
                    .entry(id.to_owned())
                    .and_modify(|v| *v = (*v).max(at))
                    .or_insert(at);
            }
        }
        if text(&r, "mode") != "single"
            || text(&r, "ownerUserId") != viewer
            || ratings
                .get(id)
                .is_some_and(|p| p.updated.as_str() >= updated)
        {
            continue;
        }
        let Ok(score) = r
            .get_f64("scoreGiven")
            .or_else(|_| r.get_i32("scoreGiven").map(f64::from))
            .or_else(|_| r.get_i64("scoreGiven").map(|v| v as f64))
        else {
            continue;
        };
        let snapshot=r.get_document("ratingSnapshots").and_then(|d|d.get_document(viewer)).map(|d|json!({"version":d.get("version"),"profileType":d.get("profileType"),"criteria":d.get("criteria"),"average":d.get("average")})).unwrap_or_default();
        ratings.insert(
            id.to_owned(),
            Rating {
                score,
                snapshot,
                updated: updated.into(),
            },
        );
    }
    Ok((ratings, dates))
}
