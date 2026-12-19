use super::{
    absolute_affinity::{number, text},
    affinity_calculation::apply_affinity,
    pair_rating_projection::{Pair, rating_pair},
    user_affinity_edge::recompute_rating_edges,
};
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
    error::Result,
    options::{DeleteOneModel, ReplaceOneModel, WriteModel},
};
use std::collections::{BTreeMap, HashSet};
pub(super) async fn backfill(db: &Database) -> Result<()> {
    let mut rates: Vec<Document> = db
        .collection::<Document>("userRates")
        .find(doc! {"campaignId":{"$exists":true,"$nin":[Bson::Null,""]}})
        .projection(doc! {"mode":1,"ownerUserId":1,"relatedUserId":1})
        .await?
        .try_collect()
        .await?;
    let mut cursor = db
        .collection::<Document>("campaignRatingSummaries")
        .find(doc! {})
        .projection(doc! {"rate":1})
        .await?;
    while let Some(row) = cursor.try_next().await? {
        if let Ok(r) = row.get_document("rate") {
            rates.push(r.clone());
        }
    }
    recompute_rating_edges(db, &rates).await
}
fn aggregate((left, right): &Pair, evidence: &[Document]) -> Option<Document> {
    let mut singles: Vec<_> = evidence
        .iter()
        .filter(|r| text(r, "mode") == "single")
        .collect();
    if !singles.iter().any(|r| !text(r, "campaignId").is_empty()) {
        return None;
    }
    singles.sort_by(|a, b| text(b, "updatedDate").cmp(text(a, "updatedDate")));
    let average = |actor: &str| {
        // An actor's own score takes precedence over a cached reciprocal score for that context.
        let mut seen = HashSet::new();
        let mut sum = 0.;
        for key in ["scoreGiven", "scoreReceived"] {
            for r in &singles {
                if (text(r, "ownerUserId") == actor) != (key == "scoreGiven") {
                    continue;
                }
                let n = number(r, key, 0.);
                if n > 0. && seen.insert(text(r, "campaignId")) {
                    sum += n;
                }
            }
        }
        sum / seen.len().max(1) as f64
    };
    let mut summary = doc! {"_id":format!("campaign-average:{left}:{right}"),"mode":"single","ownerUserId":left,"relatedUserId":right,"met":singles.iter().any(|r|r.get_bool("met")==Ok(true)),"scoreGiven":average(left),"scoreReceived":average(right)};
    for k in [
        "createdDate",
        "updatedDate",
        "eventName",
        "metEventId",
        "distanceMetersExact",
        "socialContext",
        "bridgeUserId",
        "bridgeCount",
    ] {
        if let Some(v) = singles.first()?.get(k) {
            summary.insert(k, v.clone());
        }
    }
    Some(summary)
}
pub(super) async fn project(
    db: &Database,
    pairs: &BTreeMap<Pair, Vec<Document>>,
) -> Result<BTreeMap<Pair, Document>> {
    let mut rows: Vec<_> = pairs
        .iter()
        .filter_map(|(k, rows)| aggregate(k, rows))
        .collect();
    apply_affinity(db, &mut rows, &[]).await?;
    let summaries: BTreeMap<_, _> = rows
        .into_iter()
        .filter_map(|r| Some((rating_pair(&r)?, r)))
        .collect();
    let mut writes: Vec<WriteModel> = vec![];
    let ns = db
        .collection::<Document>("campaignRatingSummaries")
        .namespace();
    for pair @ (a, b) in pairs.keys() {
        let id = format!("{a}:{b}");
        let filter = doc! {"_id":&id};
        if let Some(r) = summaries.get(pair) {
            let replacement = doc! {"_id":id,"leftUserId":a,"rightUserId":b,"rate":r,"version":1};
            writes.push(
                ReplaceOneModel::builder()
                    .namespace(ns.clone())
                    .filter(filter)
                    .replacement(replacement)
                    .upsert(true)
                    .build()
                    .into(),
            );
        } else {
            writes.push(
                DeleteOneModel::builder()
                    .namespace(ns.clone())
                    .filter(filter)
                    .build()
                    .into(),
            );
        }
    }
    db.client().bulk_write(writes).ordered(false).await?;
    Ok(summaries)
}
