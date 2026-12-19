use super::{
    feedback_counter_work::{STATES, finish_previous, prepare_change, text},
    feedback_eligibility::{feedback_bucket, save_state},
};
use crate::domain::{
    access::security::member_policy_facts::event_member_allowed,
    events::service::event_ownership::stored_status,
};
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
    error::Result as DbResult,
};
use myscoutee_base::{
    common::{iso, parse_exact_instant},
    domain::accounts::profile_strings,
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;

fn nullable(value: &str) -> Option<&str> {
    (!value.is_empty()).then_some(value)
}
pub(super) fn answer_dto(answer: &Document) -> Value {
    let mut out = json!({});
    for key in ["eventId", "cardId", "targetUserId"] {
        out[key] = json!(nullable(text(answer, key)));
    }
    for key in [
        "kind",
        "targetRole",
        "primaryValue",
        "secondaryValue",
        "eventComment",
        "submittedAtIso",
    ] {
        out[key] = json!(text(answer, key));
    }
    for key in ["personalityTraitIds", "tags"] {
        out[key] = json!(profile_strings(answer, key));
    }
    out
}

fn state_stamp(row: &Document) -> &str {
    let keys: &[&str] = if row.get_bool("removed") == Ok(true) {
        &[
            "removedAtIso",
            "updatedDate",
            "submittedAtIso",
            "createdDate",
        ]
    } else {
        &["submittedAtIso", "updatedDate", "createdDate"]
    };
    keys.iter()
        .map(|k| text(row, k))
        .find(|v| !v.is_empty())
        .unwrap_or_default()
}

pub async fn query_states(db: &Database, user: &str) -> DbResult<Value> {
    let mut answers = db
        .collection::<Document>("feedbackAnswers")
        .find(doc! {"viewerUserId":user})
        .sort(doc! {"eventId":1,"submittedAtIso":-1})
        .await?;
    let mut by_event: HashMap<String, serde_json::Map<String, Value>> = HashMap::new();
    while let Some(answer) = answers.try_next().await? {
        let id = text(&answer, "eventId");
        let card = text(&answer, "cardId");
        if !id.is_empty() && !card.is_empty() {
            by_event
                .entry(id.to_owned())
                .or_default()
                .insert(card.to_owned(), answer_dto(&answer));
        }
    }
    let mut states: Vec<Document> = db
        .collection::<Document>(STATES)
        .find(doc! {"viewerUserId":user})
        .sort(doc! {"updatedDate":-1})
        .await?
        .try_collect()
        .await?;
    states.sort_by(|a, b| state_stamp(b).cmp(state_stamp(a)));
    let mut out = Vec::with_capacity(states.len());
    for row in states {
        let id = text(&row, "eventId");
        out.push(json!({"eventId":nullable(id),"removed":row.get_bool("removed").unwrap_or(false),"submittedAtIso":text(&row,"submittedAtIso"),"removedAtIso":text(&row,"removedAtIso"),"organizerNote":text(&row,"organizerNote"),"answersByCardId":by_event.remove(id).unwrap_or_default()}));
    }
    Ok(Value::Array(out))
}

pub(super) fn owners(event: &Document) -> HashSet<String> {
    let mut ids = profile_strings(event, "admins")
        .into_iter()
        .collect::<HashSet<_>>();
    for key in ["ownerUserId", "creatorUserId"] {
        let id = text(event, key);
        if !id.is_empty() {
            ids.insert(id.to_owned());
        }
    }
    ids
}
pub(super) fn preference(event: &Document) -> (bool, usize) {
    let creator = text(event, "creatorUserId");
    (
        !creator.is_empty() && creator == text(event, "ownerUserId"),
        profile_strings(event, "acceptedMemberUserIds")
            .into_iter()
            .collect::<HashSet<_>>()
            .len(),
    )
}

pub(super) fn unlocked(event: &Document, now: OffsetDateTime) -> bool {
    parse_exact_instant(text(event, "endAtIso")).is_some_and(|end| {
        now.unix_timestamp_nanos() / 1_000_000
            >= (end + Duration::hours(2)).unix_timestamp_nanos() / 1_000_000
    })
}

pub(super) async fn feedback_event(
    db: &Database,
    user: &str,
    id: &str,
    now: OffsetDateTime,
) -> DbResult<Option<Document>> {
    let mut rows = db
        .collection::<Document>("events")
        .find(doc! {"sourceId":id})
        .await?;
    let mut event: Option<Document> = None;
    while let Some(row) = rows.try_next().await? {
        if event
            .as_ref()
            .is_none_or(|old| preference(&row) >= preference(old))
        {
            event = Some(row);
        }
    }
    Ok(event.filter(|e| {
        unlocked(e, now)
            && stored_status(e) != "T"
            && !owners(e).contains(user)
            && profile_strings(e, "acceptedMemberUserIds")
                .iter()
                .any(|uid| uid == user)
    }))
}

pub(super) async fn state_for_write(
    db: &Database,
    user: &str,
    id: &str,
    now: &str,
) -> DbResult<(Option<Document>, Document)> {
    let mut state = db
        .collection::<Document>(STATES)
        .find_one(doc! {"viewerUserId":user,"eventId":id})
        .await?;
    let mut fields = doc! {"updatedUser":user,"updatedDate":now};
    if let Some(row) = state.as_mut() {
        finish_previous(db, row).await?;
    } else {
        fields.extend(doc!{"viewerUserId":user,"eventId":id,"syncKey":Uuid::new_v4().to_string(),"removed":false,"organizerNote":"","version":0_i64,"createdUser":user,"createdDate":now});
    }
    Ok((state, fields))
}

pub(super) fn prepare_transition(
    fields: &mut Document,
    state: &Document,
    event: &Document,
    user: &str,
    submitted: bool,
    removed: bool,
) {
    let before = feedback_bucket(state);
    let after = if removed {
        "removed"
    } else if submitted {
        "feedbacked"
    } else {
        "pending"
    };
    if before == after {
        return;
    }
    let mut delta = doc! {"ownEvents":0,"pending":0,"feedbacked":0,"removed":0};
    delta.insert(before, -1);
    delta.insert(after, 1);
    let mut deltas = doc! {user:delta};
    if (before == "feedbacked") != (after == "feedbacked") {
        let amount = if after == "feedbacked" { 1 } else { -1 };
        for uid in owners(event) {
            if let Ok(entry) = deltas.get_document_mut(&uid) {
                entry.insert("ownEvents", amount);
            } else {
                deltas.insert(
                    uid,
                    doc! {"ownEvents":amount,"pending":0,"feedbacked":0,"removed":0},
                );
            }
        }
    }
    prepare_change(fields, deltas);
}

pub async fn change_state(
    db: &Database,
    profile: &Document,
    action: &str,
    id: &str,
    note: &str,
) -> Result<(), StatusCode> {
    let user = text(profile, "userId");
    if !event_member_allowed(db, &format!("feedback.{action}"), id, profile)
        .await
        .map_err(|_| STORAGE)?
    {
        return Err(StatusCode::FORBIDDEN);
    }
    let now = OffsetDateTime::now_utc();
    let event = if action == "note" {
        None
    } else {
        Some(
            feedback_event(db, user, id, now)
                .await
                .map_err(|_| STORAGE)?
                .ok_or(StatusCode::NOT_FOUND)?,
        )
    };
    let stamp = iso(now);
    let (state, mut fields) = state_for_write(db, user, id, &stamp)
        .await
        .map_err(|_| STORAGE)?;
    if let Some(event) = event {
        let removed = action == "remove";
        fields.insert("removed", removed);
        fields.insert(
            "removedAtIso",
            if removed {
                Bson::String(stamp)
            } else {
                Bson::Null
            },
        );
        let empty = Document::new();
        let previous = state.as_ref().unwrap_or(&empty);
        prepare_transition(
            &mut fields,
            previous,
            &event,
            user,
            !text(previous, "submittedAtIso").is_empty(),
            removed,
        );
    } else {
        fields.insert("organizerNote", note);
    }
    save_state(db, state.as_ref(), &fields)
        .await
        .map_err(|_| STORAGE)
}
