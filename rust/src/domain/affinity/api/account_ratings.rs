use serde::Deserialize;
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Given {
    related_user_id: String,
    score_given: f64,
}
use futures_util::TryStreamExt;
use mongodb::{Database, bson::doc, error::Result};
use std::collections::HashMap;
pub async fn scores_given(
    db: &Database,
    profile: &str,
    owners: Vec<String>,
) -> Result<HashMap<String, f64>> {
    let mut out = HashMap::new();
    if owners.is_empty() {
        return Ok(out);
    }
    let filter = doc! {"ownerUserId":profile,"relatedUserId":{"$in":owners},"campaignId":null,"scoreGiven":{"$ne":null}};
    let mut rates = db
        .collection::<Given>("userRates")
        .find(filter)
        .projection(doc! {"relatedUserId":1,"scoreGiven":1})
        .await?;
    while let Some(rate) = rates.try_next().await? {
        out.insert(rate.related_user_id, rate.score_given);
    }
    Ok(out)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SingleMeeting {
    pub owner_user_id: Option<String>,
    pub related_user_id: Option<String>,
    pub created_date: Option<String>,
    pub updated_date: Option<String>,
    pub event_name: Option<String>,
    pub affinity_score: Option<f64>,
}

pub async fn single_meetings(db: &Database, uid: &str) -> Result<Vec<SingleMeeting>> {
    let filter = doc! {"aggregated":{"$ne":true},"mode":"single","met":true,"$or":[{"ownerUserId":uid},{"relatedUserId":uid}]};
    db.collection::<SingleMeeting>("userRates").find(filter).projection(doc!{"ownerUserId":1,"relatedUserId":1,"createdDate":1,"updatedDate":1,"eventName":1,"affinityScore":1}).await?.try_collect().await
}
