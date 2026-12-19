use super::{
    absolute_affinity::{number, text},
    pair_rating_projection::rating_pair,
    user_rates::millis,
};
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
    error::Result,
    options::{UpdateOneModel, WriteModel},
};
use myscoutee_base::common::{distinct_ids, first_non_blank, iso};
use std::collections::HashMap;
use time::OffsetDateTime;
#[derive(Default)]
struct Exclusions {
    people: Vec<String>,
    pairs: Vec<String>,
}
pub(super) async fn backfill(db: &Database) -> Result<()> {
    let mut cursor = db
        .collection::<Document>("users")
        .find(doc! {"homeGameRateProjectionVersion":{"$ne":1}})
        .projection(doc! {"userId":1})
        .await?;
    let mut ids = vec![];
    while let Some(u) = cursor.try_next().await? {
        ids.push(text(&u, "userId").to_owned());
    }
    refresh_home_ratings(db, &ids, None).await
}
fn activity(latest: &mut HashMap<String, i64>, r: &Document) {
    let ms = millis(
        first_non_blank([text(r, "updatedDate"), text(r, "createdDate")]).unwrap_or_default(),
        0,
        false,
    );
    if ms <= 0 {
        return;
    }
    for id in [
        text(r, "ownerUserId"),
        text(r, "relatedUserId"),
        text(r, "secondaryRelatedUserId"),
    ] {
        if !id.is_empty() {
            let prev = latest.entry(id.to_owned()).or_default();
            *prev = ms.max(*prev);
        }
    }
}
pub(super) async fn refresh_home_ratings(
    db: &Database,
    owners: &[String],
    changed: Option<&[Document]>,
) -> Result<()> {
    let owners = distinct_ids(owners.iter().map(String::as_str));
    if owners.is_empty() {
        return Ok(());
    }
    let mut cursor=db.collection::<Document>("userRates").find(doc!{"ownerUserId":{"$in":&owners}})
 .projection(doc!{"ownerUserId":1,"mode":1,"relatedUserId":1,"secondaryRelatedUserId":1,"scoreGiven":1,"met":1,"updatedDate":1,"createdDate":1}).await?;
    let mut grouped = HashMap::<String, Exclusions>::new();
    let mut latest = HashMap::new();
    while let Some(r) = cursor.try_next().await? {
        if changed.is_none() {
            activity(&mut latest, &r);
        }
        if r.get_bool("met") != Ok(true) && number(&r, "scoreGiven", 0.) < 1. {
            continue;
        }
        let owner = text(&r, "ownerUserId");
        let group = grouped.entry(owner.into()).or_default();
        for id in [
            text(&r, "relatedUserId"),
            text(&r, "secondaryRelatedUserId"),
        ] {
            if !id.is_empty() && id != owner {
                group.people.push(id.into());
            }
        }
        if text(&r, "mode") == "pair"
            && let Some((a, b)) = rating_pair(&r)
        {
            group.pairs.push(format!("{a}:{b}"));
        }
    }
    if let Some(rows) = changed {
        for r in rows {
            activity(&mut latest, r);
        }
    }
    let now = iso(OffsetDateTime::now_utc());
    let ns = db.collection::<Document>("users").namespace();
    let mut writes: Vec<WriteModel> = vec![];
    let mut write = |id: &str, mut update: Document, ms: Option<i64>| {
        if let Some(value) = ms {
            update.insert("$max", doc! {"homeGameLastRateActivityMs":value});
        }
        writes.push(
            UpdateOneModel::builder()
                .namespace(ns.clone())
                .filter(doc! {"userId":id})
                .update(update)
                .build()
                .into(),
        );
    };
    for id in owners {
        let group = grouped.remove(&id).unwrap_or_default();
        write(
            &id,
            doc! {"$set":{"homeGameRatedUserIds":distinct_ids(group.people.iter().map(String::as_str)),"homeGameRatedPairKeys":distinct_ids(group.pairs.iter().map(String::as_str)),"homeGameRateProjectionVersion":1,"homeGameRateProjectionUpdatedAtIso":&now}},
            latest.remove(&id),
        );
    }
    if changed.is_some() {
        for (id, ms) in latest {
            write(&id, doc! {}, Some(ms));
        }
    }
    db.client().bulk_write(writes).ordered(false).await?;
    Ok(())
}
