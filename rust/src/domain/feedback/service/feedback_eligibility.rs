use super::feedback_counter_work::{STATES, finish_change, prepare_change, text};
use crate::domain::events::service::event_ownership::stored_status;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
    error::{Error, Result},
};
use myscoutee_base::{
    common::{iso, parse_exact_instant},
    domain::accounts::profile_strings,
};
use std::collections::{HashMap, HashSet};
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

type Key = (String, String);

fn preference(event: &Document) -> usize {
    let accepted = profile_strings(event, "acceptedMemberUserIds")
        .into_iter()
        .collect::<HashSet<_>>();
    accepted.len()
        + if text(event, "ownerUserId") == text(event, "creatorUserId") {
            1_000_000
        } else {
            0
        }
}

pub(super) fn feedback_bucket(row: &Document) -> &'static str {
    if row.get_bool("removed") == Ok(true) {
        "removed"
    } else if !text(row, "submittedAtIso").is_empty() {
        "feedbacked"
    } else {
        "pending"
    }
}

fn eligibility_change(
    key: &Key,
    existing: Option<&Document>,
    desired: bool,
    now: &str,
) -> Option<Document> {
    let empty = Document::new();
    let state = existing.unwrap_or(&empty);
    let bucket = feedback_bucket(state);
    let legacy = bucket != "pending";
    let eligible = state.get_bool("eligible").ok();
    let tracked = state.get_bool("counterTracked").ok();
    let current = eligible.unwrap_or(legacy);
    if current == desired && (!desired || eligible.is_some() && tracked.is_some()) {
        return None;
    }
    let mut fields = doc! {"eligible":desired,"counterTracked":desired,"updatedDate":now,"updatedUser":"feedback-counter"};
    if existing.is_none() {
        fields.extend(doc!{"viewerUserId":&key.0,"eventId":&key.1,"syncKey":Uuid::new_v4().to_string(),"version":0_i64,"removed":false,"createdDate":now,"createdUser":"feedback-counter"});
    }
    if desired != current && (desired || tracked == Some(true) || legacy) {
        let mut delta = doc! {"ownEvents":0,"pending":0,"feedbacked":0,"removed":0};
        delta.insert(bucket, if desired { 1 } else { -1 });
        prepare_change(&mut fields, doc! {&key.0:delta});
    }
    Some(fields)
}

// Save the new state and its counter command together. An outstanding change
// must be acknowledged before another writer can advance this version.
pub(super) async fn save_state(
    db: &Database,
    state: Option<&Document>,
    fields: &Document,
) -> Result<()> {
    let states = db.collection::<Document>(STATES);
    if let Some(state) = state {
        let result = states
            .update_one(
                doc! {"_id":state.get("_id"),"version":state.get("version"),"counterChangeId":null},
                doc! {"$set":fields,"$inc":{"version":1_i64}},
            )
            .await?;
        if result.matched_count != 1 {
            return Err(Error::custom("concurrent feedback change"));
        }
    } else {
        states.insert_one(fields).await?;
    }
    finish_change(db, fields).await
}

pub async fn sync_feedback_eligibility(
    db: &Database,
    ids: &[String],
    now: OffsetDateTime,
) -> Result<()> {
    project_feedback_eligibility(db, ids, now).await.map(|_| ())
}
pub async fn project_feedback_eligibility(
    db: &Database,
    ids: &[String],
    now: OffsetDateTime,
) -> Result<usize> {
    let mut updated = 0;
    let ids: HashSet<_> = ids
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    if ids.is_empty() {
        return Ok(updated);
    }
    let sources = ids.iter().copied().collect::<Vec<_>>();
    let events = db.collection::<Document>("events");
    let mut rows=events.find(doc!{"sourceId":{"$in":&sources},"generated":{"$ne":true}})
 .projection(doc!{"sourceId":1,"creatorUserId":1,"ownerUserId":1,"admins":1,"acceptedMemberUserIds":1,"status":1,"endAtIso":1}).await?;
    let mut preferred: HashMap<String, Document> = HashMap::new();
    while let Some(row) = rows.try_next().await? {
        let id = text(&row, "sourceId");
        if preferred
            .get(id)
            .is_none_or(|old| preference(&row) > preference(old))
        {
            preferred.insert(id.to_owned(), row);
        }
    }
    let mut desired = HashSet::new();
    let mut projected = vec![];
    let mut waiting = vec![];
    for id in ids {
        let event = preferred.get(id).filter(|e| stored_status(e) != "T");
        if let Some(event) = event
            && let Some(end) = parse_exact_instant(text(event, "endAtIso"))
        {
            if end + Duration::hours(2) > now {
                waiting.push(id);
                continue;
            }
            let mut excluded = profile_strings(event, "admins")
                .into_iter()
                .collect::<HashSet<_>>();
            excluded.insert(text(event, "ownerUserId").to_owned());
            excluded.insert(text(event, "creatorUserId").to_owned());
            for uid in profile_strings(event, "acceptedMemberUserIds") {
                if !excluded.contains(&uid) {
                    desired.insert((uid, id.to_owned()));
                }
            }
        }
        projected.push(id);
    }
    let mut rows = db
        .collection::<Document>(STATES)
        .find(doc! {"eventId":{"$in":sources}})
        .sort(doc! {"eventId":1,"updatedDate":-1})
        .await?;
    let stamp = iso(now);
    let mut seen = HashSet::new();
    while let Some(mut state) = rows.try_next().await? {
        super::feedback_counter_work::finish_previous(db, &mut state).await?;
        let key = (
            text(&state, "viewerUserId").to_owned(),
            text(&state, "eventId").to_owned(),
        );
        if key.0.is_empty() || key.1.is_empty() || !seen.insert(key.clone()) {
            continue;
        }
        if let Some(fields) = eligibility_change(&key, Some(&state), desired.remove(&key), &stamp) {
            if fields.contains_key("counterChangeId") {
                updated += 1;
            }
            save_state(db, Some(&state), &fields).await?;
        }
    }
    for key in desired {
        if let Some(fields) = eligibility_change(&key, None, true, &stamp) {
            if fields.contains_key("counterChangeId") {
                updated += 1;
            }
            save_state(db, None, &fields).await?;
        }
    }
    for (value, batch) in [(true, projected), (false, waiting)] {
        if !batch.is_empty() {
            events
                .update_many(
                    doc! {"sourceId":{"$in":batch}},
                    doc! {"$set":{"feedbackCountersProjected":value}},
                )
                .await?;
        }
    }
    Ok(updated)
}
