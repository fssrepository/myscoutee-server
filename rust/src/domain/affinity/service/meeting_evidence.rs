use super::{
    absolute_affinity::text, affinity_calculation::raw_rates,
    affinity_recompute_task::user_changed, home_game_rating_projection::refresh_home_ratings,
    pair_rating_projection::persist, rating_updates::project_mutual_meetings,
    user_rates_sync::WRITE,
};
use mongodb::{
    Database,
    bson::{Document, doc},
    error::{Error, Result},
    options::{UpdateOneModel, WriteModel},
};
use myscoutee_base::common::{distinct_ids, iso, parse_exact_instant};
use std::collections::HashSet;
const SYSTEM: &str = "event-friendship-projection";
// Each table is a separate meeting. Regular events pass all participants as one table.
pub async fn record_meetings(
    db: &Database,
    event: &str,
    title: &str,
    stamp: &str,
    tables: &[Vec<String>],
) -> Result<()> {
    let at = iso(parse_exact_instant(stamp).ok_or_else(|| Error::custom("invalid meeting time"))?);
    let _guard = WRITE.lock().await;
    let ns = db.collection::<Document>("userRates").namespace();
    let mut writes: Vec<WriteModel> = vec![];
    let mut seen = HashSet::new();
    let mut participants = HashSet::new();
    for table in tables {
        let mut ids = distinct_ids(table.iter().map(String::as_str));
        if ids.len() < 2 {
            continue;
        }
        ids.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
        participants.extend(ids.iter().cloned());
        for (i, left) in ids.iter().enumerate() {
            for right in &ids[i + 1..] {
                if tables.len() > 1 && !seen.insert((left.clone(), right.clone())) {
                    continue;
                }
                let key = format!(
                    "event-met:{}:{event}:{}:{left}:{right}",
                    event.encode_utf16().count(),
                    left.encode_utf16().count()
                );
                let identity = doc! {"_id":&key,"syncKey":&key,"mode":"single","createdDate":&at,"createdUser":SYSTEM,"ownerUserId":left,"relatedUserId":right,"scoreGiven":0,"scoreReceived":0,"mutuallyRated":false};
                let update = doc! {"updatedDate":&at,"updatedUser":SYSTEM,"met":true,"metEventId":event,"eventName":title};
                let filter = doc! {"mode":"single","campaignId":null,"$or":[{"ownerUserId":left,"relatedUserId":right},{"ownerUserId":right,"relatedUserId":left},{"syncKey":key}]};
                writes.push(
                    UpdateOneModel::builder()
                        .namespace(ns.clone())
                        .filter(filter)
                        .update(doc! {"$set":update,"$setOnInsert":identity})
                        .upsert(true)
                        .build()
                        .into(),
                );
                if writes.len() == 500 {
                    db.client()
                        .bulk_write(std::mem::take(&mut writes))
                        .ordered(false)
                        .await?;
                }
            }
        }
    }
    if !writes.is_empty() {
        db.client().bulk_write(writes).ordered(false).await?;
    }
    project_recorded_meetings(db, participants).await
}
async fn project_recorded_meetings(db: &Database, users: HashSet<String>) -> Result<()> {
    if users.is_empty() {
        return Ok(());
    }
    let ids = users.iter().cloned().collect::<Vec<_>>();
    let (mut meetings, evidence): (Vec<_>, Vec<_>) = raw_rates(db, &ids, vec![])
        .await?
        .into_iter()
        .partition(|r| {
            r.get_bool("met") == Ok(true)
                && users.contains(text(r, "ownerUserId"))
                && users.contains(text(r, "relatedUserId"))
        });
    let profiles = persist(db, &mut meetings, evidence).await?;
    if !meetings.is_empty() {
        project_mutual_meetings(db, &meetings)
            .await
            .map_err(|e| Error::custom(e.to_string()))?;
    }
    refresh_home_ratings(db, &ids, Some(&meetings)).await?;
    for u in profiles.values() {
        user_changed(db, u).await?;
    }
    Ok(())
}
