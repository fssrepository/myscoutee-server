use super::{activities_members::text, event_ownership::stored_status};
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
    error::Result,
};
use myscoutee_base::{
    common::{distinct_ids, sortable_date},
    domain::accounts::{count, profile_strings},
};
use std::collections::{HashMap, HashSet};
use time::OffsetDateTime;

pub(crate) fn generated_slot(row: &Document) -> bool {
    row.get_bool("generated") == Ok(true)
        || text(row, "eventType").eq_ignore_ascii_case("slot")
        || !text(row, "parentEventId").is_empty()
}
pub(super) fn slot_parent(row: &Document) -> bool {
    row.get_bool("slotsEnabled") == Ok(true)
        && !generated_slot(row)
        && row
            .get_array("slotTemplates")
            .is_ok_and(|list| !list.is_empty())
}
pub(super) fn slot_parent_full(slots: &[Bson]) -> bool {
    slots.iter().all(|v| {
        v.as_document().is_some_and(|s| {
            let total = count(s, "capacityTotal");
            total > 0 && count(s, "acceptedMembers") >= total
        })
    })
}

fn slot_occurrence(parent: &Document, slot: &Document) -> Bson {
    let mut accepted: HashSet<_> = profile_strings(slot, "acceptedMemberUserIds")
        .into_iter()
        .collect();
    accepted.extend(profile_strings(parent, "admins"));
    let joined = if accepted.is_empty() {
        count(slot, "acceptedMembers")
    } else {
        accepted.len() as i64
    };
    let ids: HashSet<_> = profile_strings(slot, "pendingMemberUserIds")
        .into_iter()
        .collect();
    let pending = if ids.is_empty() {
        count(slot, "pendingMembers")
    } else {
        ids.difference(&accepted).count() as i64
    };
    let total = slot
        .get_array("subEventDefinitions")
        .into_iter()
        .flatten()
        .filter_map(Bson::as_document)
        .filter(|d| d.get_bool("optional") != Ok(true))
        .map(|d| count(d, "capacityMax"))
        .filter(|n| *n > 0)
        .min()
        .unwrap_or_else(|| count(slot, "capacityTotal"));
    let mut result = doc! {"id":text(slot,"sourceId"),"parentEventId":text(parent,"sourceId"),"capacityTotal":total.max(joined) as i32,"acceptedMembers":joined as i32,"pendingMembers":pending as i32};
    for k in [
        "slotTemplateId",
        "title",
        "timeframe",
        "startAtIso",
        "endAtIso",
    ] {
        result.insert(k, text(slot, k));
    }
    Bson::Document(result)
}

fn upcoming_slots(parent: &Document, rows: Vec<Document>, now: OffsetDateTime) -> Vec<Bson> {
    let cutoff = (now.unix_timestamp_nanos() / 1_000_000) as i64 - 3_600_000;
    let rank = |row: &Document| {
        let owner = text(row, "ownerUserId");
        (
            !owner.is_empty() && owner == text(row, "creatorUserId"),
            sortable_date(text(row, "updatedDate")),
        )
    };
    let mut chosen: Vec<Document> = Vec::new();
    let mut positions = HashMap::<String, usize>::new();
    for row in rows {
        let id = text(&row, "sourceId");
        if id.is_empty()
            || text(&row, "parentEventId") != text(parent, "sourceId")
            || stored_status(&row) == "T"
            || sortable_date(text(&row, "endAtIso")) < cutoff
        {
            continue;
        }
        if let Some(&i) = positions.get(id) {
            if rank(&row) > rank(&chosen[i]) {
                chosen[i] = row
            }
        } else {
            positions.insert(id.to_owned(), chosen.len());
            chosen.push(row)
        }
    }
    chosen.sort_by_key(|row| sortable_date(text(row, "startAtIso")));
    chosen
        .iter()
        .map(|slot| slot_occurrence(parent, slot))
        .collect()
}

pub(super) async fn refresh_event_slots(db: &Database, id: &str) -> Result<()> {
    let events = db.collection::<Document>("events");
    let projection = doc! {"sourceId":1,"parentEventId":1,"generated":1,"eventType":1,"admins":1,"slotsEnabled":1,"slotTemplates":1,"capacityTotal":1,"acceptedMembers":1,"upcomingSlots":1,"full":1};
    let changed: Vec<Document> = events
        .find(doc! {"sourceId":id})
        .projection(projection.clone())
        .await?
        .try_collect()
        .await?;
    let ids = distinct_ids(changed.iter().map(|row| {
        let parent = text(row, "parentEventId");
        if parent.is_empty() { id } else { parent }
    }));
    for source in ids {
        let other;
        let parents = if source == id {
            &changed
        } else {
            other = events
                .find(doc! {"sourceId":&source})
                .projection(projection.clone())
                .await?
                .try_collect::<Vec<Document>>()
                .await?;
            &other
        };
        let slots = if let Some(parent) = parents.last().filter(|_| parents.iter().any(slot_parent))
        {
            let rows=events.find(doc!{"parentEventId":&source}).projection(doc!{"sourceId":1,"parentEventId":1,"ownerUserId":1,"creatorUserId":1,"updatedDate":1,"status":1,"slotTemplateId":1,"title":1,"timeframe":1,"startAtIso":1,"endAtIso":1,"subEventDefinitions":1,"capacityTotal":1,"acceptedMembers":1,"pendingMembers":1,"acceptedMemberUserIds":1,"pendingMemberUserIds":1}).await?.try_collect().await?;
            upcoming_slots(parent, rows, OffsetDateTime::now_utc())
        } else {
            vec![]
        };
        for row in parents {
            if generated_slot(row) {
                continue;
            }
            let (next, full) = if slot_parent(row) {
                (slots.as_slice(), slot_parent_full(&slots))
            } else {
                let total = count(row, "capacityTotal");
                (&[][..], total > 0 && count(row, "acceptedMembers") >= total)
            };
            if (row.get_bool("full") == Ok(true)) == full
                && row
                    .get_array("upcomingSlots")
                    .map(Vec::as_slice)
                    .unwrap_or_default()
                    == next
            {
                continue;
            }
            events
                .update_one(
                    doc! {"_id":row.get("_id")},
                    doc! {"$set":{"upcomingSlots":next.to_vec(),"full":full}},
                )
                .await?;
        }
    }
    Ok(())
}
