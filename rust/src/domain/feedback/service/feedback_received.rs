use super::{
    feedback::{answer_dto, owners, preference, unlocked},
    feedback_counter_work::{STATES, text},
};
use crate::domain::events::service::event_ownership::stored_status;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
    error::Result,
};
use myscoutee_base::common::{initials, parse_exact_instant};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use time::OffsetDateTime;

pub(super) async fn feedback_events(
    db: &Database,
    user: &str,
    organizer: bool,
    campaign: &str,
    event_id: Option<&str>,
) -> Result<Vec<Document>> {
    let membership = if organizer {
        "admins"
    } else {
        "acceptedMemberUserIds"
    };
    let mut filter =
        doc! {membership:user,"generated":{"$ne":true},"sourceId":{"$exists":true,"$ne":""}};
    if let Some(id) = event_id {
        filter.insert("sourceId", id);
    }
    let mut rows=db.collection::<Document>("events").find(filter)
 .projection(doc!{"sourceId":1,"creatorUserId":1,"ownerUserId":1,"admins":1,"acceptedMemberUserIds":1,"pendingMemberUserIds":1,"status":1,"endAtIso":1,"startAtIso":1,"title":1,"subtitle":1,"imageUrl":1,"timeframe":1,"mode":1,"campaignId":1}).await?;
    let mut preferred: HashMap<String, Document> = HashMap::new();
    while let Some(row) = rows.try_next().await? {
        let id = text(&row, "sourceId");
        if !id.is_empty()
            && preferred
                .get(id)
                .is_none_or(|old| preference(&row) >= preference(old))
        {
            preferred.insert(id.to_owned(), row);
        }
    }
    let now = OffsetDateTime::now_utc();
    let mut out: Vec<_> = preferred
        .into_values()
        .filter(|e| {
            stored_status(e) != "T"
                && unlocked(e, now)
                && organizer == owners(e).contains(user)
                && (campaign.trim().is_empty() || e.get_str("campaignId") == Ok(campaign))
        })
        .collect();
    let start = |row: &Document| {
        parse_exact_instant(text(row, "startAtIso"))
            .map(|d| d.unix_timestamp_nanos() / 1_000_000)
            .unwrap_or(i128::MAX)
    };
    out.sort_by(|a, b| {
        start(a)
            .cmp(&start(b))
            .then_with(|| {
                text(a, "title")
                    .encode_utf16()
                    .cmp(text(b, "title").encode_utf16())
            })
            .then_with(|| {
                text(a, "sourceId")
                    .encode_utf16()
                    .cmp(text(b, "sourceId").encode_utf16())
            })
    });
    Ok(out)
}

pub(super) async fn profiles(
    db: &Database,
    ids: HashSet<String>,
) -> Result<HashMap<String, Document>> {
    let mut out = HashMap::new();
    if ids.is_empty() {
        return Ok(out);
    }
    let mut rows=db.collection::<Document>("users").find(doc!{"userId":{"$in":ids.into_iter().collect::<Vec<_>>()}})
 .projection(doc!{"userId":1,"name":1,"initials":1,"gender":1,"images":1,"age":1,"city":1,"traitLabel":1}).await?;
    while let Some(row) = rows.try_next().await? {
        out.insert(text(&row, "userId").to_owned(), row);
    }
    Ok(out)
}

pub(super) fn gender(u: &Document) -> &'static str {
    if text(u, "gender") == "woman" {
        "woman"
    } else {
        "man"
    }
}

#[derive(Default)]
struct Entry {
    viewer: String,
    submitted: String,
    updated: String,
    note: String,
    answers: Vec<Value>,
}
impl Entry {
    fn stamp(&self) -> &str {
        if self.updated.is_empty() {
            &self.submitted
        } else {
            &self.updated
        }
    }
    fn response(self, id: &str, profiles: &HashMap<String, Document>) -> Value {
        let empty = Document::new();
        let profile = profiles.get(&self.viewer).unwrap_or(&empty);
        let name = match text(profile, "name") {
            "" => self.viewer.as_str(),
            s => s,
        };
        let initials = match text(profile, "initials") {
            "" => initials(name),
            s => s.to_owned(),
        };
        let image = profile
            .get_array("images")
            .ok()
            .and_then(|a| a.first())
            .and_then(Bson::as_str)
            .unwrap_or_default()
            .trim();
        json!({"viewerUserId":self.viewer,"eventId":id,"viewerName":name,"viewerInitials":initials,"viewerGender":gender(profile),"viewerImageUrl":image,"submittedAtIso":self.submitted,"updatedAtIso":self.updated,"organizerNote":self.note,"answers":self.answers})
    }
}
async fn received_entries(
    db: &Database,
    user: &str,
    ids: &[&str],
) -> Result<HashMap<String, Vec<Entry>>> {
    let mut entries: HashMap<String, Vec<Entry>> = HashMap::new();
    let mut positions = HashMap::new();
    let filter = doc! {"eventId":{"$in":ids.to_vec()},"viewerUserId":{"$ne":user}};
    for (collection, order) in [
        (STATES, "updatedDate"),
        ("feedbackAnswers", "submittedAtIso"),
    ] {
        let mut rows = db
            .collection::<Document>(collection)
            .find(filter.clone())
            .sort(doc! {"eventId":1,order:-1})
            .await?;
        while let Some(row) = rows.try_next().await? {
            let id = text(&row, "eventId");
            let uid = text(&row, "viewerUserId");
            if uid.is_empty() || uid == user || id.is_empty() {
                continue;
            }
            let list = entries.entry(id.to_owned()).or_default();
            let pos = *positions
                .entry((id.to_owned(), uid.to_owned()))
                .or_insert_with(|| {
                    list.push(Entry {
                        viewer: uid.to_owned(),
                        ..Default::default()
                    });
                    list.len() - 1
                });
            let entry = &mut list[pos];
            if entry.submitted.is_empty() {
                entry.submitted = text(&row, "submittedAtIso").to_owned();
            }
            if entry.updated.is_empty() {
                entry.updated = text(&row, order).to_owned();
            }
            if collection == STATES {
                entry.note = text(&row, "organizerNote").to_owned();
            } else {
                entry.answers.push(answer_dto(&row));
            }
        }
    }
    Ok(entries)
}
pub(super) async fn received_by_event(
    db: &Database,
    user: &str,
    owned: &[Document],
) -> Result<Vec<Value>> {
    let mut out = vec![];
    if owned.is_empty() {
        return Ok(out);
    }
    let ids: Vec<_> = owned.iter().map(|e| text(e, "sourceId")).collect();
    let mut entries = received_entries(db, user, &ids).await?;
    let viewers = entries
        .values()
        .flatten()
        .map(|e| e.viewer.clone())
        .collect();
    let users = profiles(db, viewers).await?;
    for id in ids {
        let Some(mut rows) = entries.remove(id) else {
            continue;
        };
        rows.retain(|entry| !entry.note.is_empty() || !entry.answers.is_empty());
        if rows.is_empty() {
            continue;
        }
        rows.sort_by(|a, b| b.stamp().cmp(a.stamp()));
        let entries = rows
            .into_iter()
            .map(|e| e.response(id, &users))
            .collect::<Vec<_>>();
        out.push(json!({"eventId":id,"entries":entries}));
    }
    Ok(out)
}

pub async fn received(db: &Database, user: &str) -> Result<Value> {
    let owned = feedback_events(db, user, true, "", None).await?;
    Ok(Value::Array(received_by_event(db, user, &owned).await?))
}

pub async fn stat(db: &Database, profile: &Document, id: &str) -> Result<Value> {
    let user = text(profile, "userId");
    if user.is_empty()
        || id.is_empty()
        || feedback_events(db, user, true, "", Some(id))
            .await?
            .is_empty()
    {
        return Ok(json!({"eventId":id,"totalResponses":0,"sections":[]}));
    }
    let rows = received_entries(db, user, &[id])
        .await?
        .remove(id)
        .unwrap_or_default();
    let mut total = 0;
    let mut counts: [HashMap<String, usize>; 3] = Default::default();
    for entry in rows {
        if entry.note.is_empty() && entry.answers.is_empty() {
            continue;
        }
        total += 1;
        let mut primary = "";
        let mut secondary = "";
        let mut traits = HashSet::new();
        for answer in &entry.answers {
            if !answer["kind"]
                .as_str()
                .is_some_and(|kind| kind.eq_ignore_ascii_case("event"))
            {
                continue;
            }
            if primary.is_empty() {
                primary = answer["primaryValue"].as_str().unwrap_or_default();
            }
            if secondary.is_empty() {
                secondary = answer["secondaryValue"].as_str().unwrap_or_default();
            }
            if traits.is_empty() {
                traits.extend(
                    answer["personalityTraitIds"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str),
                );
            }
        }
        for (index, key) in [primary, secondary].into_iter().enumerate() {
            if !key.is_empty() {
                *counts[index].entry(key.to_owned()).or_default() += 1;
            }
        }
        for key in traits {
            *counts[2].entry(key.to_owned()).or_default() += 1;
        }
    }
    let mut sections = vec![];
    for (name, values) in ["overall", "improve", "traits"].into_iter().zip(counts) {
        let mut items = values.into_iter().collect::<Vec<_>>();
        items.sort_by(|(a, ac), (b, bc)| {
            bc.cmp(ac)
                .then_with(|| a.encode_utf16().cmp(b.encode_utf16()))
        });
        let options = items
            .into_iter()
            .map(|(key, n)| json!({"key":key,"count":n}))
            .collect::<Vec<_>>();
        sections.push(json!({"key":name,"responseCount":total,"options":options}));
    }
    Ok(json!({"eventId":id,"totalResponses":total,"sections":sections}))
}
