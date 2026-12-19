use super::{
    feedback::feedback_event,
    feedback_counter_work::{STATES, text},
    feedback_received::{gender, profiles},
};
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
    error::Result,
};
use myscoutee_base::{
    common::{distinct_ids, parse_exact_instant},
    domain::accounts::{count, profile_strings},
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use time::OffsetDateTime;

pub(super) fn mingle(event: &Document) -> bool {
    text(event, "mode").eq_ignore_ascii_case("Mingle")
}

// Mingle feedback follows first encounter order across completed rounds.
// Sharing an event or a different table does not grant access to a profile.
async fn completed_peers(
    db: &Database,
    user: &str,
    ids: Vec<&str>,
) -> Result<HashMap<String, Vec<String>>> {
    let mut peers: HashMap<String, Vec<String>> = HashMap::new();
    if ids.is_empty() {
        return Ok(peers);
    }
    let mut rows = db
        .collection::<Document>("activityMingleRounds")
        .find(doc! {"eventId":{"$in":ids},"status":"COMPLETED"})
        .sort(doc! {"roundNumber":1})
        .projection(doc! {"eventId":1,"tables.memberUserIds":1})
        .await?;
    while let Some(row) = rows.try_next().await? {
        for table in row
            .get_array("tables")
            .into_iter()
            .flatten()
            .filter_map(Bson::as_document)
        {
            let members = profile_strings(table, "memberUserIds");
            if members.iter().any(|id| id == user) {
                peers
                    .entry(text(&row, "eventId").to_owned())
                    .or_default()
                    .extend(members);
            }
        }
    }
    for list in peers.values_mut() {
        *list = distinct_ids(list.iter().map(String::as_str));
    }
    Ok(peers)
}

pub(super) fn event_label(event: &Document) -> String {
    let Some(start) = parse_exact_instant(text(event, "startAtIso")) else {
        return "Recent event".into();
    };
    let day = start.weekday().to_string();
    let month = start.month().to_string();
    format!(
        "{}, {} {} {:02}:{:02}",
        &day[..3],
        &month[..3],
        start.day(),
        start.hour(),
        start.minute()
    )
}

fn card(event: &Document, person: &Document, host: bool) -> Value {
    let id = text(event, "sourceId");
    let uid = text(person, "userId");
    let (kind, role, key) = if host {
        ("event", "Admin", format!("feedback-event-{id}"))
    } else {
        (
            "attendee",
            "Member",
            format!("feedback-attendee-{id}-{uid}"),
        )
    };
    let age = count(person, "age");
    let name = match text(person, "name") {
        "" => uid,
        s => s,
    };
    let image = profile_strings(person, "images")
        .into_iter()
        .next()
        .unwrap_or_default();
    json!({"id":key,"eventId":id,"kind":kind,"attendeeUserId":(!host).then_some(uid),"targetUserId":uid,"targetRole":role,
 "eventTitle":text(event,"title"),"eventSubtitle":text(event,"subtitle"),"eventImageUrl":text(event,"imageUrl"),"eventTimeframe":text(event,"timeframe"),"eventStartAtIso":text(event,"startAtIso"),"eventLabel":event_label(event),
 "targetName":name,"targetAge":(age>0).then_some(age),"targetCity":text(person,"city"),"targetGender":gender(person),"targetTraitLabel":text(person,"traitLabel"),"targetImageUrl":image,
 "answerPrimary":"","answerSecondary":"","eventComment":"","selectedTraitIds":[]})
}

pub(super) async fn cards_by_event(
    db: &Database,
    profile: &Document,
    events: &[Document],
) -> Result<HashMap<String, Vec<Value>>> {
    let uid = text(profile, "userId");
    let mut ids = HashSet::new();
    let mut mingle_ids = vec![];
    let mut attendees = HashMap::new();
    for event in events {
        let id = text(event, "sourceId");
        for key in ["creatorUserId", "ownerUserId"] {
            let target = text(event, key);
            if !target.is_empty() {
                ids.insert(target.to_owned());
            }
        }
        if mingle(event) {
            mingle_ids.push(id);
            continue;
        }
        let mut list = profile_strings(event, "acceptedMemberUserIds");
        list.extend(profile_strings(event, "pendingMemberUserIds"));
        ids.extend(list.iter().cloned());
        attendees.insert(id.to_owned(), distinct_ids(list.iter().map(String::as_str)));
    }
    for (id, list) in completed_peers(db, uid, mingle_ids).await? {
        ids.extend(list.iter().cloned());
        attendees.insert(id, list);
    }
    let mut users = profiles(db, ids).await?;
    users.insert(uid.to_owned(), profile.clone());
    let mut out = HashMap::new();
    for event in events {
        let id = text(event, "sourceId");
        let host = users
            .get(text(event, "creatorUserId"))
            .or_else(|| users.get(text(event, "ownerUserId")))
            .unwrap_or(profile);
        let host_id = text(host, "userId");
        let mut cards = vec![card(event, host, true)];
        for target in attendees.get(id).into_iter().flatten() {
            if target == uid || target == host_id {
                continue;
            }
            if let Some(person) = users.get(target) {
                cards.push(card(event, person, false));
            }
            if !mingle(event) && cards.len() == 6 {
                break;
            }
        }
        out.insert(id.to_owned(), cards);
    }
    Ok(out)
}

fn merge_answers(cards: &mut [Value], answers: &[Document]) {
    let mut direct = HashMap::new();
    let mut by_target = HashMap::new();
    for row in answers {
        direct.insert(text(row, "cardId"), row);
        let kind = text(row, "kind");
        let target = if kind == "event" {
            ""
        } else {
            text(row, "targetUserId")
        };
        by_target
            .entry((kind.to_owned(), target.to_owned()))
            .or_insert(row);
    }
    for card in cards {
        let kind = card["kind"].as_str().unwrap_or_default();
        let target = if kind == "event" {
            ""
        } else {
            card["targetUserId"].as_str().unwrap_or_default()
        };
        let Some(row) = direct
            .get(card["id"].as_str().unwrap_or_default())
            .or_else(|| by_target.get(&(kind.to_owned(), target.to_owned())))
        else {
            continue;
        };
        card["answerPrimary"] = json!(text(row, "primaryValue"));
        card["answerSecondary"] = json!(text(row, "secondaryValue"));
        card["eventComment"] = json!(text(row, "eventComment"));
        card["selectedTraitIds"] = json!(profile_strings(row, "personalityTraitIds"));
    }
}

pub async fn detail(db: &Database, profile: &Document, id: &str) -> Result<Value> {
    let empty =
        || json!({"eventId":id,"title":"","submittedAtIso":"","organizerNote":"","cards":[]});
    let user = text(profile, "userId");
    if user.is_empty() || id.is_empty() {
        return Ok(empty());
    }
    let Some(event) = feedback_event(db, user, id, OffsetDateTime::now_utc()).await? else {
        return Ok(empty());
    };
    let mut cards = cards_by_event(db, profile, std::slice::from_ref(&event))
        .await?
        .remove(id)
        .unwrap_or_default();
    let filter = doc! {"viewerUserId":user,"eventId":id};
    let state = db
        .collection::<Document>(STATES)
        .find_one(filter.clone())
        .await?
        .unwrap_or_default();
    let answers: Vec<_> = db
        .collection::<Document>("feedbackAnswers")
        .find(filter)
        .await?
        .try_collect()
        .await?;
    merge_answers(&mut cards, &answers);
    Ok(
        json!({"eventId":id,"title":text(&event,"title"),"submittedAtIso":text(&state,"submittedAtIso"),"organizerNote":text(&state,"organizerNote"),"cards":cards}),
    )
}
