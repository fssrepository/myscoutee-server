use super::{
    activities_members::{member_snapshot, text},
    event_ownership::stored_status,
};
use crate::domain::events::{
    dto::events_dtos::EventDetail, mapper::activity_event_detail::event_detail,
};
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
};
use myscoutee_base::domain::accounts::count;
use myscoutee_base::{
    common::bootstrap::Error,
    domain::accounts::{FriendshipReads, service::friendship_facts::FriendshipFacts},
};

fn detail_score(row: &Document) -> usize {
    let creator = text(row, "creatorUserId");
    let mut score = if !creator.is_empty() && creator == text(row, "ownerUserId") {
        1000000
    } else {
        0
    };
    for (key, weight) in [
        ("subEventDefinitions", 10000),
        ("slotTemplates", 1000),
        ("policies", 100),
    ] {
        score += row.get_array(key).map_or(0, Vec::len) * weight;
    }
    if !matches!(row.get("pricing"), None | Some(Bson::Null)) {
        score += 50
    }
    if !text(row, "sourceLink").is_empty() {
        score += 10
    }
    if !text(row, "blindMode").is_empty() {
        score += 5
    }
    score
}

pub async fn visible_detail(
    db: &Database,
    user: &Document,
    id: &str,
) -> Result<Option<Document>, Error> {
    Ok(visible_record(db, user, id, false)
        .await?
        .map(|(row, _)| row))
}

pub async fn load_event_detail(
    db: &Database,
    user: &Document,
    id: &str,
) -> Result<Option<EventDetail>, Error> {
    let Some((row, admin)) = visible_record(db, user, id, true).await? else {
        return Ok(None);
    };
    map_detail(row, admin)
}

pub async fn moderation_detail(
    db: &Database,
    id: &str,
    owner: &str,
) -> Result<Option<EventDetail>, Error> {
    let Some(row) = db
        .collection::<Document>("events")
        .find_one(doc! {"sourceId":id,"ownerUserId":owner})
        .await?
    else {
        return Ok(None);
    };
    map_detail(row, true)
}

fn map_detail(row: Document, admin: bool) -> Result<Option<EventDetail>, Error> {
    let full = row.get_bool("full") == Ok(true)
        || if row.get_bool("slotsEnabled") == Ok(true) && row.get_bool("generated") != Ok(true) {
            super::event_slot_read_model::slot_parent_full(
                row.get_array("upcomingSlots")
                    .map(Vec::as_slice)
                    .unwrap_or_default(),
            )
        } else {
            let total = count(&row, "capacityTotal");
            total > 0 && count(&row, "acceptedMembers") >= total
        };
    let status = stored_status(&row).to_owned();
    Ok(Some(event_detail(row, admin, &status, full)?))
}

async fn visible_record(
    db: &Database,
    user: &Document,
    id: &str,
    full: bool,
) -> Result<Option<(Document, bool)>, Error> {
    let uid = text(user, "userId");
    if uid.is_empty() || id.trim().is_empty() {
        return Ok(None);
    }
    let best = select_detail_record(db, id, full).await?;
    let Some(best) = best else { return Ok(None) };
    if best.get_str("workspaceGroupId").ok() != user.get_str("workspaceGroupId").ok() {
        return Ok(None);
    }
    let creator = text(&best, "creatorUserId");
    if creator == uid {
        return Ok(Some((best, true)));
    }
    let snapshot = member_snapshot(db, "event", text(&best, "sourceId"), true).await?;
    for key in [
        "admins",
        "acceptedMemberUserIds",
        "pendingRequestMemberUserIds",
        "invitedMemberUserIds",
    ] {
        if snapshot
            .get_array(key)
            .is_ok_and(|ids| ids.iter().any(|id| id.as_str() == Some(uid)))
        {
            return Ok(Some((best, key == "admins")));
        }
    }
    let kind = text(&best, "eventType").to_ascii_lowercase();
    if best.get_bool("generated") == Ok(true)
        || !text(&best, "parentEventId").is_empty()
        || matches!(kind.as_str(), "slot" | "tournament-room")
        || stored_status(&best) != "A"
    {
        return Ok(None);
    }
    match text(&best, "visibility") {
        "Invitation only" => return Ok(None),
        "Friends only" if !FriendshipFacts(db).pair_exists(creator, uid).await? => return Ok(None),
        _ => (),
    }
    Ok(Some((best, false)))
}

pub(super) async fn preferred_record(db: &Database, id: &str) -> Result<Option<Document>, Error> {
    select_detail_record(db, id, false).await
}
async fn select_detail_record(
    db: &Database,
    id: &str,
    full: bool,
) -> Result<Option<Document>, Error> {
    let events = db.collection::<Document>("events");
    let mut query = events.find(doc! {"sourceId":id.trim()});
    if !full {
        query=query.projection(doc!{"ownerUserId":1,"creatorUserId":1,"subEventDefinitions":1,"slotTemplates":1,"policies":1,"pricing":1,"sourceLink":1,"blindMode":1,"workspaceGroupId":1,"sourceId":1,"eventType":1,"generated":1,"parentEventId":1,"visibility":1,"status":1});
    }
    let mut rows = query.await?;
    let mut best = None;
    let mut highest = 0;
    while let Some(row) = rows.try_next().await? {
        let score = detail_score(&row);
        if best.is_none() || score > highest {
            best = Some(row);
            highest = score;
        }
    }
    Ok(best)
}

use super::{
    activities_members::member_id,
    event_checkout_slots::definition_parent,
    event_join::{join_has, join_snapshot},
};
use crate::domain::{
    access::security::member_policy_facts::event_member_allowed,
    events::{
        dto::events_dtos::{EventSubEventsQuery, EventSubEventsResult, EventSubEventsSlot},
        mapper::activity_event_sub_events::{
            SlotQuery, SlotStates, apply_slot_states, main_event_item, slot_owner,
        },
    },
};
use axum::http::StatusCode;
use mongodb::error::Result as DbResult;
use myscoutee_base::common::first_non_blank;
use std::collections::{HashMap, HashSet};
use time::OffsetDateTime;

pub async fn load_sub_events(
    db: &Database,
    user: &Document,
    q: EventSubEventsQuery,
) -> Result<Option<EventSubEventsResult>, StatusCode> {
    let unavailable = |_| StatusCode::SERVICE_UNAVAILABLE;
    let Some((row, id)) =
        definition_parent(db, user, q.event_id.as_deref().unwrap_or_default(), false)
            .await
            .map_err(unavailable)?
    else {
        return Ok(None);
    };
    let query = SlotQuery::new(q, OffsetDateTime::now_utc())?;
    let enabled = main_runtime_owner(&row);
    let status = stored_status(&row).to_owned();
    let parent = event_detail(row, false, &status, false).map_err(unavailable)?;
    let mut page = query.page(&id, &parent);
    if page.slots.is_empty()
        && let Some(slot) = main_runtime_slot(db, &parent, enabled).await?
        && (query
            .query
            .calendar_time_zone
            .as_deref()
            .unwrap_or_default()
            .trim()
            .is_empty()
            || query.overlaps(&slot))
    {
        page.slots.push(slot);
        page.total = 1;
        page.next_cursor = None;
    }
    let uid = text(user, "userId");
    let mut states = None;
    if query.query.participant_only == Some(true) && !page.slots.is_empty() {
        if has_main_event(&page.slots) {
            if !join_has(&join_snapshot(db, &id).await?, "acceptedMemberUserIds", uid) {
                page.slots.clear()
            }
        } else {
            let stage_states = read_slot_states(db, &page.slots, None)
                .await
                .map_err(unavailable)?;
            participant_slots(db, &mut page.slots, uid, &stage_states)
                .await
                .map_err(unavailable)?;
            states = Some(stage_states);
        }
    }
    if query.calendar {
        page.total = page.slots.len();
        page.calendar_cells = query.compact(&mut page.slots)
    }
    if !page.slots.is_empty() {
        let states = match states {
            Some(rows) => rows,
            None => read_slot_states(db, &page.slots, None)
                .await
                .map_err(unavailable)?,
        };
        let resources = if has_main_event(&page.slots) {
            read_slot_states(db, &page.slots, Some(uid))
                .await
                .map_err(unavailable)?
        } else {
            SlotStates::new()
        };
        apply_slot_states(&mut page.slots, &resources, &states).map_err(unavailable)?;
    }
    page.can_access_resources = event_member_allowed(db, "resource.assign.subject", &id, user)
        .await
        .map_err(unavailable)?;
    Ok(Some(page))
}

async fn main_runtime_slot(
    db: &Database,
    parent: &EventDetail,
    enabled: bool,
) -> Result<Option<EventSubEventsSlot>, StatusCode> {
    if parent.id.is_empty() || !enabled {
        return Ok(None);
    }
    let Some(runtime) = db
        .collection::<Document>("activityEventRuntimeItems")
        .find_one(doc! {"eventId":&parent.id,"runtimeKind":"MAIN_EVENT","status":{"$ne":"D"}})
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
    else {
        return Ok(None);
    };
    let members = join_snapshot(db, &parent.id).await?;
    let id = first_non_blank([text(&runtime, "recordId"), &member_id(&runtime)])
        .unwrap_or_default()
        .to_owned();
    let field = |key: &str, fallback: &str| {
        first_non_blank([text(&runtime, key), fallback])
            .unwrap_or_default()
            .to_owned()
    };
    let from = field("startAtIso", &parent.start_at_iso);
    let to = field("endAtIso", &parent.end_at_iso);
    let mut item = main_event_item(parent, &parent.id, &id, &from, &to);
    item.id = Some(id.clone());
    item.name = Some(field("title", &parent.title));
    item.description = Some(field("description", &parent.subtitle));
    item.location = Some(field("location", &parent.location));
    item.created_by_user_id = Some(field("createdByUserId", &parent.creator_user_id));
    item.members_accepted = Some(count(&members, "acceptedMembers") as i32);
    item.members_pending = Some(count(&members, "pendingMembers") as i32);
    Ok(Some(EventSubEventsSlot {
        id,
        parent_event_id: parent.id.clone(),
        title: item.name.clone(),
        timeframe: Some(field("timeframe", &parent.timeframe)),
        start_at: from,
        end_at: to,
        sub_event_items: vec![item],
        ..Default::default()
    }))
}
fn has_main_event(slots: &[EventSubEventsSlot]) -> bool {
    slots
        .iter()
        .flat_map(|s| &s.sub_event_items)
        .any(|i| i.runtime_kind.as_deref() == Some("MAIN_EVENT"))
}

async fn read_slot_states(
    db: &Database,
    slots: &[EventSubEventsSlot],
    uid: Option<&str>,
) -> DbResult<SlotStates> {
    let mut states = SlotStates::new();
    let mut owners = HashSet::new();
    let mut requested = HashSet::new();
    for slot in slots {
        let owner = slot_owner(slot);
        owners.insert(owner);
        for item in &slot.sub_event_items {
            if let Some(id) = &item.id {
                requested.insert((owner, id.as_str()));
            }
        }
    }
    if requested.is_empty() {
        return Ok(states);
    }
    let mut filter =
        doc! {"ownerId":{"$in":owners.into_iter().collect::<Vec<_>>()},"status":{"$ne":"D"}};
    let mut projection = doc! {"ownerId":1,"subEventId":1};
    let (collection, fields) = if let Some(uid) = uid {
        filter.insert("assetOwnerUserId", uid);
        (
            "activityResources",
            "assetAssignmentIds assetSettingsByType supplyContributionEntriesByAssetId resourceMetricsByType",
        )
    } else {
        (
            "activitySubEventStageRuntime",
            "stageStatus stageStatusReason stageStatusUpdatedAt stageFinalizedAt stageFinalizedByUserId groupsCount stageResultRevision",
        )
    };
    for field in fields.split_whitespace() {
        projection.insert(field, 1);
    }
    let mut rows = db
        .collection::<Document>(collection)
        .find(filter)
        .projection(projection)
        .await?;
    while let Some(row) = rows.try_next().await? {
        let key = (text(&row, "ownerId"), text(&row, "subEventId"));
        if requested.contains(&key) {
            states.insert((key.0.to_owned(), key.1.to_owned()), row);
        }
    }
    Ok(states)
}
#[derive(Default)]
struct SlotParticipation {
    events: Vec<String>,
    groups: Vec<String>,
    items: Vec<Vec<String>>,
}
async fn participant_slots(
    db: &Database,
    slots: &mut Vec<EventSubEventsSlot>,
    uid: &str,
    states: &SlotStates,
) -> DbResult<()> {
    let mut manual = HashMap::<String, Vec<String>>::new();
    if !states.is_empty() {
        let runtimes: Vec<_> = states.values().map(member_id).collect();
        let mut rows = db
            .collection::<Document>("activitySubEventGroups")
            .find(doc! {"ownerId":{"$in":runtimes},"status":{"$ne":"D"}})
            .projection(doc! {"groupId":1,"ownerId":1})
            .await?;
        while let Some(row) = rows.try_next().await? {
            manual
                .entry(text(&row, "ownerId").into())
                .or_default()
                .push(text(&row, "groupId").into())
        }
    }
    let mut candidates = Vec::new();
    let mut owners = HashMap::<&str, HashSet<String>>::new();
    for slot in slots.iter() {
        let owner = slot_owner(slot);
        let mut candidate = SlotParticipation {
            events: vec![owner.to_owned()],
            ..Default::default()
        };
        if slot.id != owner {
            candidate.events.push(slot.id.clone())
        }
        for (j, item) in slot.sub_event_items.iter().enumerate() {
            let sub = item
                .id
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("subevent-{}", j + 1));
            let mut ids = vec![sub.clone()];
            ids.extend(
                candidate
                    .events
                    .iter()
                    .map(|event| format!("{event}:{sub}")),
            );
            owners
                .entry("subEvent")
                .or_default()
                .extend(ids.iter().cloned());
            candidate.items.push(ids);
            if let Some(state) = states.get(&(owner.to_owned(), sub.clone()))
                && let Some(ids) = manual.get(&member_id(state))
            {
                candidate.groups.extend(ids.iter().cloned())
            }
            for n in 1..=item.groups_count.unwrap_or_default() {
                candidate
                    .groups
                    .extend([format!("{sub}:group:{n}"), format!("{sub}-group-{n}")])
            }
        }
        owners
            .entry("event")
            .or_default()
            .extend(candidate.events.iter().cloned());
        owners
            .entry("group")
            .or_default()
            .extend(candidate.groups.iter().cloned());
        candidates.push(candidate);
    }
    let mut accepted = HashMap::<&str, HashSet<String>>::new();
    for (kind, ids) in owners {
        if ids.is_empty() {
            continue;
        }
        let mut rows=db.collection::<Document>("activityMembers").find(doc!{"userId":uid,"status":"accepted","ownerType":kind,"ownerId":{"$in":ids.into_iter().collect::<Vec<_>>()}}).projection(doc!{"ownerId":1}).await?;
        while let Some(row) = rows.try_next().await? {
            accepted
                .entry(kind)
                .or_default()
                .insert(text(&row, "ownerId").to_owned());
        }
    }
    let has = |kind: &str, ids: &[String]| {
        accepted
            .get(kind)
            .is_some_and(|set| ids.iter().any(|id| set.contains(id)))
    };
    *slots = std::mem::take(slots)
        .into_iter()
        .zip(candidates)
        .filter_map(|(mut slot, c)| {
            if has("event", &c.events) || has("group", &c.groups) {
                return Some(slot);
            }
            let mut visible = HashSet::new();
            for (j, item) in slot.sub_event_items.iter().enumerate() {
                if !has("subEvent", &c.items[j]) {
                    continue;
                }
                if item.groups_count.unwrap_or_default() > 0
                    || item
                        .tournament_leaderboard_type
                        .as_deref()
                        .is_some_and(|v| {
                            v.trim().eq_ignore_ascii_case("Score")
                                || v.trim().eq_ignore_ascii_case("Fifa")
                        })
                {
                    return Some(slot);
                }
                visible.insert(j);
            }
            if visible.is_empty() {
                return None;
            }
            slot.sub_event_items = slot
                .sub_event_items
                .into_iter()
                .enumerate()
                .filter_map(|(i, item)| visible.contains(&i).then_some(item))
                .collect();
            Some(slot)
        })
        .collect();
    Ok(())
}

fn main_runtime_owner(row: &Document) -> bool {
    if row.get_bool("generated") == Ok(true) || matches!(stored_status(row), "D" | "T" | "I") {
        return false;
    }
    if row.get_bool("slotsEnabled") == Ok(true)
        && row
            .get_array("slotTemplates")
            .into_iter()
            .flatten()
            .filter_map(Bson::as_document)
            .any(|slot| slot.get_bool("closed") != Ok(true))
    {
        return false;
    }
    row.get_bool("subEventsEnabled") != Ok(true)
        || !["subEventDefinitions", "subEvents"].iter().any(|key| {
            row.get_array(key)
                .into_iter()
                .flatten()
                .any(|item| item != &Bson::Null)
        })
}

pub(super) async fn sync_main_runtime(
    db: &Database,
    event: &Document,
    now: &str,
    actor: &str,
    scheduled: bool,
) -> mongodb::error::Result<()> {
    let id = text(event, "sourceId");
    let coll = db.collection::<Document>("activityEventRuntimeItems");
    let key = doc! {"eventId":id,"runtimeKind":"MAIN_EVENT"};
    let old = coll.find_one(key.clone()).await?.unwrap_or_default();
    if !scheduled && !main_runtime_owner(event) {
        if !old.is_empty() && text(&old, "status") != "D" {
            coll.update_one(
                doc! {"_id":old.get("_id")},
                doc! {"$set":{"status":"D","updatedUser":actor,"updatedDate":now}},
            )
            .await?;
        }
        return Ok(());
    }
    let mut patch = doc! {"ownerId":id,"subEventId":null,"status":"A","createdByUserId":text(event,"creatorUserId"),"description":text(event,"subtitle")};
    for k in ["title", "timeframe", "startAtIso", "endAtIso", "location"] {
        patch.insert(k, text(event, k));
    }
    if !scheduled
        && !text(&old, "recordId").is_empty()
        && !text(&old, "syncKey").is_empty()
        && patch.keys().all(|k| text(&old, k) == text(&patch, k))
    {
        return Ok(());
    }
    patch.insert("updatedUser", actor);
    patch.insert("updatedDate", now);
    if text(&old, "recordId").is_empty() {
        patch.insert("recordId", format!("main-event:{id}"));
    }
    if text(&old, "syncKey").is_empty() {
        patch.insert(
            "syncKey",
            if scheduled {
                format!("scheduler:main-event-runtime:{id}")
            } else {
                uuid::Uuid::new_v4().to_string()
            },
        );
    }
    if text(&old, "createdDate").is_empty() {
        patch.insert("createdDate", now);
        patch.insert("createdUser", actor);
    }
    coll.update_one(key, doc! {"$set":patch})
        .upsert(true)
        .await?;
    Ok(())
}
