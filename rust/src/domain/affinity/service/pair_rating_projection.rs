use super::absolute_affinity::{number, text};
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
    error::Result,
    options::{DeleteOneModel, ReplaceOneModel, WriteModel},
};
use std::collections::{BTreeMap, BTreeSet, HashSet};

pub(super) type Pair = (String, String);
fn key(row: &Document) -> Option<Pair> {
    if !text(row, "campaignId").is_empty() {
        return None;
    }
    rating_pair(row)
}

pub(super) fn rating_pair(row: &Document) -> Option<Pair> {
    let first = text(row, "relatedUserId");
    let second = text(
        row,
        if text(row, "mode") == "pair" {
            "secondaryRelatedUserId"
        } else {
            "ownerUserId"
        },
    );
    if first.is_empty() || second.is_empty() || first == second {
        return None;
    }
    Some(if first.encode_utf16().cmp(second.encode_utf16()).is_lt() {
        (first.into(), second.into())
    } else {
        (second.into(), first.into())
    })
}

fn rating(d: &Document) -> f64 {
    let given = number(d, "scoreGiven", 0.0);
    let score = if given <= 0.0 {
        number(d, "scoreReceived", 0.0)
    } else {
        given
    };
    if (1.0..=10.0).contains(&score) {
        score
    } else {
        0.0
    }
}

const PAIR_CRITERIA: [&str; 4] = ["chemistry", "interests", "values", "compatibility"];
pub(super) fn valid_snapshot(detail: &Document, score: f64) -> Option<[f64; 4]> {
    let keys = match text(detail, "profileType") {
        "dating" => ["attraction", "personality", "interests", "values"],
        "dating-pair" => PAIR_CRITERIA,
        "campaign" => ["relevance", "appeal", "clarity", "collaboration"],
        "work" => ["fit", "interests", "communication", "collaboration"],
        "service-interest" => ["relevance", "clarity", "confidence", "value"],
        "service" => ["quality", "reliability", "communication", "value"],
        _ => return None,
    };
    let criteria = detail.get_document("criteria").ok()?;
    if number(detail, "version", 0.) != 1. || criteria.len() != keys.len() {
        return None;
    }
    let values = keys.map(|key| number(criteria, key, 0.));
    if values
        .iter()
        .any(|v| !(1.0..=10.).contains(v) || v.fract() != 0.)
    {
        return None;
    }
    let avg = values.iter().sum::<f64>() / values.len() as f64;
    ((avg - number(detail, "average", 0.)).abs() < 1e-6 && (avg - score).abs() < 1e-6)
        .then_some(values)
}

fn summary((left, right): &Pair, rows: &[Document]) -> Option<Document> {
    let mut seen = HashSet::new();
    let mut bridges = BTreeSet::new();
    let mut rated = BTreeSet::new();
    let (mut latest, mut total, mut detailed, mut social) = (None, 0.0, 0_i32, false);
    let mut criteria = [0.0; 4];
    // The aggregation orders equal pairs by date and document id descending.
    for row in rows {
        if !text(row, "campaignId").is_empty() {
            continue;
        }
        let voter = text(row, "ownerUserId");
        if text(row, "mode") == "single" {
            if number(row, "scoreGiven", 0.0) > 0.0 {
                rated.insert(voter);
            }
            if number(row, "scoreReceived", 0.0) > 0.0 {
                rated.insert(text(row, "relatedUserId"));
            }
            continue;
        }
        let score = rating(row);
        if row.get_bool("aggregated") == Ok(true)
            || voter.is_empty()
            || score == 0.0
            || !seen.insert(voter)
        {
            continue;
        }
        latest.get_or_insert(row);
        total += score;
        if text(row, "socialContext") == "separated-friends" {
            social = true;
            let bridge = if voter == left || voter == right {
                text(row, "bridgeUserId")
            } else {
                voter
            };
            if !bridge.is_empty() && bridge != left && bridge != right {
                bridges.insert(bridge);
            }
        }
        if let Ok(detail) = row
            .get_document("ratingSnapshots")
            .and_then(|d| d.get_document(voter))
            && text(detail, "profileType") == "dating-pair"
            && let Some(values) = valid_snapshot(detail, score)
        {
            for (sum, value) in criteria.iter_mut().zip(values) {
                *sum += value
            }
            detailed += 1;
        }
    }
    let latest = latest?;
    let mut result = doc! {"mode":"pair","aggregated":true,"relatedUserId":left,"secondaryRelatedUserId":right,
    "ratedUserIds":rated.into_iter().collect::<Vec<_>>(),"voteCount":seen.len() as i32,"detailedVoteCount":detailed,
    "scoreReceived":total/seen.len() as f64,"bridgeCount":bridges.len() as i32};
    if social {
        result.insert("socialContext", "separated-friends");
    }
    if let Some(bridge) = bridges.first() {
        result.insert("bridgeUserId", *bridge);
    }
    if detailed > 0 {
        let values = criteria.map(|value| value / f64::from(detailed));
        let mut detail = Document::new();
        for (name, value) in PAIR_CRITERIA.into_iter().zip(values) {
            detail.insert(name, value);
        }
        result.insert("ratingSnapshots",doc!{"aggregate":{"version":1,"profileType":"dating-pair","criteria":detail,"average":values.iter().sum::<f64>()/values.len() as f64}});
    }
    for name in ["createdDate", "updatedDate", "distanceMetersExact"] {
        if let Some(v) = latest
            .get(name)
            .filter(|v| !matches!(v, mongodb::bson::Bson::Null))
        {
            result.insert(name, v.clone());
        }
    }
    if !result.contains_key("createdDate")
        && let Some(v) = latest.get("updatedDate")
    {
        result.insert("createdDate", v.clone());
    }
    Some(result)
}

pub(super) async fn persist(
    db: &Database,
    rates: &mut [Document],
    evidence: Vec<Document>,
) -> Result<std::collections::HashMap<String, Document>> {
    use super::{affinity_calculation::apply_affinity, user_rates::rate_id};
    let users = apply_affinity(db, rates, &evidence).await?;
    let mut batch = BTreeMap::<Pair, Vec<Document>>::new();
    let mut replaced = HashSet::new();
    for r in rates.iter() {
        replaced.insert(rate_id(r));
        if let Some(k) = rating_pair(r) {
            batch.entry(k).or_default().push(r.clone());
        }
    }
    for r in evidence {
        if let Some(k) = rating_pair(&r)
            && let Some(rows) = batch.get_mut(&k)
            && !replaced.contains(&rate_id(&r))
        {
            rows.push(r)
        }
    }
    for rows in batch.values_mut() {
        rows.sort_by(|a, b| {
            text(b, "updatedDate")
                .cmp(text(a, "updatedDate"))
                .then_with(|| rate_id(b).cmp(&rate_id(a)))
        })
    }
    write(db, &batch, rates).await?;
    super::user_affinity_edge::write_rating_edges(db, batch).await?;
    Ok(users)
}
async fn write(
    db: &Database,
    batch: &BTreeMap<Pair, Vec<Document>>,
    rates: &[Document],
) -> Result<()> {
    let ns = db.collection::<Document>("userRates").namespace();
    let mut writes = Vec::<WriteModel>::new();
    for r in rates {
        writes.push(
            ReplaceOneModel::builder()
                .namespace(ns.clone())
                .filter(doc! {"_id":r.get("_id")})
                .replacement(r.clone())
                .upsert(true)
                .build()
                .into(),
        );
    }
    for (pair, rows) in batch {
        if !rows
            .iter()
            .any(|r| text(r, "mode") == "pair" && text(r, "campaignId").is_empty())
        {
            continue;
        }
        let filter = doc! {"_id":format!("pair-average:{}:{}",pair.0,pair.1)};
        if let Some(replacement) = summary(pair, rows) {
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
    if !writes.is_empty() {
        db.client().bulk_write(writes).ordered(true).await?;
    }
    Ok(())
}

pub async fn rebuild(db: &Database, affected: Option<Vec<String>>) -> Result<()> {
    let mut scope = doc! {"mode":{"$in":["pair","single"]},"campaignId":null};
    if let Some(ids) = affected {
        if ids.is_empty() {
            return Ok(());
        }
        let included = doc! {"$in":ids};
        scope.insert("relatedUserId", included.clone());
        scope.insert(
            "$or",
            vec![
                doc! {"mode":"single","ownerUserId":included.clone()},
                doc! {"mode":"pair","secondaryRelatedUserId":included},
            ],
        );
    }
    let stages = [
        doc! {"$match":scope},
        doc! {"$set":{"a":{"$cond":[{"$eq":["$mode","pair"]},"$secondaryRelatedUserId","$ownerUserId"]}}},
        doc! {"$set":{"left":{"$min":["$relatedUserId","$a"]},"right":{"$max":["$relatedUserId","$a"]}}},
        doc! {"$sort":{"left":1,"right":1,"updatedDate":-1,"_id":-1}},
    ];
    let mut cursor = db
        .collection::<Document>("userRates")
        .aggregate(stages)
        .allow_disk_use(true)
        .await?;
    let mut pairs = BTreeMap::<Pair, Vec<Document>>::new();
    while let Some(row) = cursor.try_next().await? {
        let Some(pair) = key(&row) else { continue };
        if pairs.len() >= 250 && !pairs.contains_key(&pair) {
            write(db, &pairs, &[]).await?;
            pairs.clear()
        }
        pairs.entry(pair).or_default().push(row);
    }
    write(db, &pairs, &[]).await
}
