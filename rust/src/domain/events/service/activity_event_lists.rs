use super::{
    activities_event_leaderboard::owner_roster_fields,
    activities_members::{managers_by_event, member_id, roster_snapshot, status, text},
    event_join::event_record_rank,
    event_ownership::stored_status,
    event_slot_read_model::generated_slot,
    event_watch::SUBSCRIPTIONS,
};
use crate::domain::{
    events::{dto::events_dtos::Event, mapper::activity_event::MappingContext},
    payments::service::event_checkout_basket::load_card_states,
};
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
    error::Result,
};
use myscoutee_base::{
    common::{distinct_ids, first_non_blank, sortable_date},
    domain::accounts::profile_strings,
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

struct EventList {
    mapping: MappingContext,
    uid: String,
    rows: Vec<Document>,
    tracked: HashSet<String>,
}

fn event_card_fields() -> Document {
    [
        "workspaceGroupId",
        "sourceId",
        "campaignId",
        "ownerUserId",
        "status",
        "admins",
        "avatar",
        "title",
        "subtitle",
        "timeframe",
        "unread",
        "activity",
        "creatorUserId",
        "creatorName",
        "creatorInitials",
        "creatorCity",
        "organizerUserId",
        "visibility",
        "startAtIso",
        "endAtIso",
        "distanceKm",
        "imageUrl",
        "location",
        "locationCoordinates",
        "capacityMin",
        "capacityMax",
        "capacityTotal",
        "full",
        "ticketing",
        "approvalRequired",
        "paymentDeadlineHours",
        "paymentDeadlineEnabled",
        "pricing",
        "policiesEnabled",
        "policies",
        "parentEventId",
        "slotTemplateId",
        "generated",
        "eventType",
        "mode",
        "slotsEnabled",
        "slotTemplates",
        "upcomingSlots",
        "subEventsEnabled",
        "subEventDefinitions",
        "subEvents",
        "currentStage",
        "acceptedMembers",
        "pendingMembers",
        "acceptedMemberUserIds",
        "pendingMemberUserIds",
        "invitedMemberUserIds",
        "pendingRequestMemberUserIds",
        "topics",
        "rating",
        "boost",
        "affinity",
    ]
    .into_iter()
    .map(|name| (name.to_owned(), Bson::Int32(1)))
    .collect()
}

fn source(row: &Document) -> &str {
    text(row, "sourceId")
}
fn ids(rows: &[Document]) -> Vec<String> {
    distinct_ids(rows.iter().map(source))
}
fn event_order(a: &Document, b: &Document) -> std::cmp::Ordering {
    sortable_date(text(a, "startAtIso"))
        .cmp(&sortable_date(text(b, "startAtIso")))
        .then_with(|| source(a).encode_utf16().cmp(source(b).encode_utf16()))
}
pub(super) fn preferred_rows(rows: impl IntoIterator<Item = Document>) -> Vec<Document> {
    let mut result = Vec::<Document>::new();
    let mut positions = HashMap::<String, usize>::new();
    for row in rows {
        let id = source(&row);
        if let Some(&i) = positions.get(id) {
            if event_record_rank(&row) >= event_record_rank(&result[i]) {
                result[i] = row
            }
        } else {
            positions.insert(id.into(), result.len());
            result.push(row)
        }
    }
    result
}
impl EventList {
    async fn find(&self, db: &Database, mut q: Document, cards: bool) -> Result<Vec<Document>> {
        q.insert(
            "workspaceGroupId",
            self.mapping
                .viewer
                .get("workspaceGroupId")
                .cloned()
                .unwrap_or(Bson::Null),
        );
        let events = db.collection::<Document>("events");
        let explore = q.get_str("status") == Ok("A");
        let mut query = events.find(q);
        if cards {
            let mut fields = event_card_fields();
            if explore {
                for key in [
                    "creatorGender",
                    "blindMode",
                    "sourceLink",
                    "autoInviter",
                    "frequency",
                ] {
                    fields.insert(key, 1);
                }
            }
            query = query
                .projection(fields)
                .sort(doc! {"startAtIso":1,"sourceId":1});
        }
        let mut cursor = query.await?;
        let mut rows = Vec::new();
        while let Some(mut row) = cursor.try_next().await? {
            if source(&row).is_empty() {
                continue;
            }
            row.insert("status", stored_status(&row).to_owned());
            rows.push(row);
        }
        Ok(rows)
    }
    async fn by_ids(&self, db: &Database, ids: &[String], cards: bool) -> Result<Vec<Document>> {
        if ids.is_empty() {
            return Ok(vec![]);
        }
        self.find(db, doc! {"sourceId":{"$in":ids}}, cards).await
    }
    // Current membership snapshots are needed for unpaged responses only.
    async fn snapshots(&mut self, db: &Database) -> Result<()> {
        let mut rosters=owner_roster_fields(db,"event",ids(&self.rows),doc!{"ownerId":1,"ownerType":1,"userId":1,"role":1,"status":1,"actionAtIso":1,"requestKind":1,"pendingSource":1,"organizerOnly":1}).await?;
        let legacy = rosters
            .iter()
            .filter(|(_, rows)| {
                rows.iter()
                    .any(|r| !matches!(text(r, "role"), "Admin" | "Member" | "Manager"))
            })
            .map(|(id, _)| id.clone())
            .collect();
        let mut managers = managers_by_event(db, legacy).await?;
        let mut preferred = HashMap::<&str, &Document>::new();
        for row in &self.rows {
            let id = source(row);
            if preferred
                .get(id)
                .is_none_or(|current| event_record_rank(row) >= event_record_rank(current))
            {
                preferred.insert(id, row);
            }
        }
        for (id, event) in preferred {
            let mut rows = rosters.remove(id).unwrap_or_default();
            let mut snapshot = roster_snapshot(
                "event",
                id,
                event,
                &mut rows,
                &managers.remove(id).unwrap_or_default(),
                true,
            );
            snapshot.insert(
                "capacityTotal",
                event.get("capacityTotal").cloned().unwrap_or(Bson::Null),
            );
            self.mapping.snapshots.insert(id.to_owned(), snapshot);
            if let Some(m) = rows
                .iter()
                .find(|r| text(r, "userId") == self.uid && status(r) == "pending")
            {
                self.mapping
                    .pending_kinds
                    .insert(id.into(), text(m, "requestKind").into());
            }
        }
        Ok(())
    }

    fn member_ids(&self, row: &Document, key: &str) -> Vec<String> {
        profile_strings(self.mapping.snapshots.get(source(row)).unwrap_or(row), key)
    }
    fn admin(&self, row: &Document) -> bool {
        text(row, "creatorUserId") == self.uid || self.member_ids(row, "admins").contains(&self.uid)
    }
    fn for_owner(&self, row: &Document, owner: &str) -> Document {
        let mut copy = row.clone();
        copy.insert("ownerUserId", owner);
        let admins = self.member_ids(row, "admins");
        copy.insert(
            "admins",
            distinct_ids(
                admins
                    .iter()
                    .map(String::as_str)
                    .chain(std::iter::once(text(row, "creatorUserId"))),
            ),
        );
        copy
    }
    async fn load(&mut self, db: &Database, kind: &str, paged: bool) -> Result<()> {
        let direct = matches!(kind, "my-events" | "drafts" | "invitations");
        let cards = paged || kind == "trash";
        if kind != "attending" {
            let mut q = doc! {"sourceId":{"$exists":true,"$ne":""},"generated":{"$ne":true}};
            if cards {
                q.insert(
                    "$or",
                    vec![doc! {"ownerUserId":&self.uid}, doc! {"admins":&self.uid}],
                );
            } else {
                q.insert("admins", &self.uid);
            }
            self.rows = self.find(db, q, cards).await?;
            self.rows.sort_by(event_order);
        }
        if !direct {
            self.load_membership(db, kind == "trash").await?;
            let mut tracked = self
                .mapping
                .membership
                .keys()
                .cloned()
                .collect::<HashSet<_>>();
            if !cards {
                let ids = tracked.iter().cloned().collect::<Vec<_>>();
                for child in self.by_ids(db, &ids, false).await? {
                    let parent = text(&child, "parentEventId");
                    if !parent.is_empty() && generated_slot(&child) {
                        tracked.remove(source(&child));
                        tracked.insert(parent.into());
                    }
                }
            }
            self.tracked = tracked.clone();
            for r in &self.rows {
                tracked.remove(source(r));
            }
            let ids = tracked.into_iter().collect::<Vec<_>>();
            let members = self.by_ids(db, &ids, cards).await?;
            self.rows.extend(members);
            if kind == "attending" {
                self.rows = preferred_rows(std::mem::take(&mut self.rows));
            } else if cards {
                self.load_watches(db).await?;
                let ids = self.mapping.watched.iter().cloned().collect::<Vec<_>>();
                let extra = self.by_ids(db, &ids, true).await?;
                self.rows.extend(
                    extra
                        .into_iter()
                        .filter(|r| root_event(r) && stored_status(r) != "T"),
                );
            }
        }
        if !cards && kind != "calendar" {
            self.snapshots(db).await?
        }
        Ok(())
    }
    fn direct_rows(&self) -> Vec<&Document> {
        let mut out: Vec<_> = self
            .rows
            .iter()
            .filter(|r| {
                text(r, "ownerUserId") == self.uid
                    || profile_strings(r, "admins").contains(&self.uid)
            })
            .collect();
        out.sort_by(|a, b| event_order(a, b));
        out
    }
    fn hosting(&self, drafts: bool) -> Vec<Document> {
        let mut seen = HashSet::new();
        self.direct_rows()
            .into_iter()
            .filter(|r| {
                stored_status(r) != "T"
                    && self.admin(r)
                    && seen.insert(source(r))
                    && (!drafts || stored_status(r) != "A")
            })
            .map(|r| self.for_owner(r, &self.uid))
            .collect()
    }
    async fn invitations(&self, db: &Database) -> Result<Vec<Document>> {
        let trash = self
            .direct_rows()
            .into_iter()
            .filter(|r| stored_status(r) == "T")
            .map(source)
            .collect::<HashSet<_>>();
        let rows=self.find(db,doc!{"invitedMemberUserIds":&self.uid,"status":"A","generated":{"$ne":true},"sourceId":{"$exists":true,"$ne":""}},false).await?;
        let mut unique = HashMap::<String, Document>::new();
        for r in &rows {
            let id = source(r);
            if !trash.contains(id)
                && (self
                    .member_ids(r, "invitedMemberUserIds")
                    .contains(&self.uid)
                    || self.member_state(r) == "I")
            {
                unique.insert(id.to_owned(), self.for_owner(r, &self.uid));
            }
        }
        let mut out: Vec<_> = unique.into_values().collect();
        out.sort_by(event_order);
        Ok(out)
    }
    fn member_state(&self, r: &Document) -> &str {
        self.mapping
            .membership
            .get(source(r))
            .map(String::as_str)
            .unwrap_or_default()
    }
    fn participating(&self, r: &Document) -> bool {
        self.tracked.contains(source(r)) || !self.member_state(r).is_empty()
    }
    fn user_rows(&self, kind: &str) -> Vec<Document> {
        if kind == "attending" {
            return self
                .rows
                .iter()
                .filter(|r| {
                    text(r, "creatorUserId") != self.uid
                        && stored_status(r) != "T"
                        && matches!(self.member_state(r), "accepted" | "pending")
                })
                .map(|r| self.for_owner(r, &self.uid))
                .collect();
        }
        let mut out = Vec::new();
        let mut direct = HashSet::new();
        let roots = self.rows.iter().filter(|r| root_event(r));
        for row in roots.clone().filter(|r| text(r, "ownerUserId") == self.uid) {
            if self.admin(row) {
                out.push(row.clone())
            } else if stored_status(row) == "T" || self.participating(row) {
                out.push(self.for_owner(row, &self.uid))
            } else {
                continue;
            }
            direct.insert(source(row));
        }
        for row in preferred_rows(roots.cloned()) {
            if text(&row, "creatorUserId") != self.uid
                && stored_status(&row) != "T"
                && !direct.contains(source(&row))
                && self.participating(&row)
            {
                out.push(self.for_owner(&row, &self.uid))
            }
        }
        if kind == "trash" {
            out.retain(|r| stored_status(r) == "T" || self.member_state(r) == "deleted");
        }
        out
    }

    fn new(user: &Document) -> Self {
        Self {
            mapping: MappingContext {
                viewer: user.clone(),
                ..Default::default()
            },
            uid: text(user, "userId").to_owned(),
            rows: vec![],
            tracked: HashSet::new(),
        }
    }
    async fn details(&mut self, db: &Database, page: &[Document]) -> Result<Vec<Event>> {
        if page.is_empty() {
            return Ok(vec![]);
        }
        let sources = ids(page);
        let full = self.by_ids(db, &sources, false).await?;
        let mut by_doc = HashMap::new();
        let mut by_source = HashMap::<&str, &Document>::new();
        for r in &full {
            let id = member_id(r);
            if !id.is_empty() {
                by_doc.insert(id, r);
            }
            if by_source
                .get(source(r))
                .is_none_or(|cur| event_record_rank(r) >= event_record_rank(cur))
            {
                by_source.insert(source(r), r);
            }
        }
        let mut creators = HashSet::new();
        let mut hydrated = Vec::with_capacity(page.len());
        for r in page {
            let row = by_doc
                .get(&member_id(r))
                .or_else(|| by_source.get(source(r)))
                .copied()
                .unwrap_or(r);
            let owner = text(r, "ownerUserId");
            if let Some(id) =
                first_non_blank([text(row, "organizerUserId"), text(row, "creatorUserId")])
            {
                creators.insert(id.to_owned());
            }
            hydrated.push(if !owner.is_empty() && owner != text(row, "ownerUserId") {
                self.for_owner(row, owner)
            } else {
                row.clone()
            });
        }
        let states = load_card_states(db, &self.uid, &sources).await?;
        self.mapping.checkout = states.results;
        self.mapping.pending_reasons = states.reasons;
        if !creators.is_empty() {
            let mut cursor = db
                .collection::<Document>("users")
                .find(doc! {"userId":{"$in":creators.into_iter().collect::<Vec<_>>()}})
                .projection(doc! {"userId":1,"images":1})
                .await?;
            while let Some(u) = cursor.try_next().await? {
                if let Some(url) = profile_strings(&u, "images").into_iter().next() {
                    self.mapping.avatars.insert(text(&u, "userId").into(), url);
                }
            }
        }
        hydrated
            .into_iter()
            .map(|r| self.mapping.event(r))
            .collect()
    }
}

fn root_event(row: &Document) -> bool {
    !generated_slot(row) && !text(row, "eventType").eq_ignore_ascii_case("tournament-room")
}
fn list_end(row: &Document) -> i64 {
    let end = sortable_date(text(row, "endAtIso"));
    if end > 0 {
        end
    } else {
        sortable_date(text(row, "startAtIso"))
    }
}

fn event_window<'a>(
    rows: &'a [Document],
    limit: i32,
    cursor: &str,
) -> (&'a [Document], Option<String>) {
    let cursor = cursor.trim();
    let parsed = serde_json::from_str::<HashMap<String, String>>(cursor);
    let id = match &parsed {
        Ok(m) => m.get("id").map_or("", |s| s.trim()),
        Err(_) => cursor,
    };
    let start = if id.is_empty() {
        0
    } else {
        rows.iter()
            .position(|r| source(r) == id)
            .map_or(0, |i| i + 1)
    };
    let end = rows.len().min(start + limit.max(1) as usize);
    let page = &rows[start..end];
    let next = page
        .last()
        .filter(|_| end < rows.len())
        .map(|r| json!({"id":source(r)}).to_string());
    (page, next)
}

pub async fn list_events(
    db: &Database,
    user: &Document,
    kind: &str,
    limit: Option<i32>,
    cursor: &str,
) -> Result<Value> {
    let paged = limit.is_some() || !cursor.trim().is_empty();
    let mut list = EventList::new(user);
    list.load(db, kind, paged).await?;
    let mut rows = match kind {
        "my-events" => list.hosting(false),
        "invitations" => list.invitations(db).await?,
        _ => list.user_rows(kind),
    };
    rows.sort_by(event_order);
    if !paged {
        let items = rows
            .into_iter()
            .map(|r| list.mapping.event(r))
            .collect::<Result<Vec<_>>>()?;
        return Ok(json!(items));
    }
    let size = if matches!(kind, "invitations" | "my-events") {
        let now = time::OffsetDateTime::now_utc()
            .unix_timestamp_nanos()
            .div_euclid(1_000_000) as i64;
        rows.retain(|r| list_end(r) >= now);
        limit.unwrap_or(10)
    } else {
        limit.unwrap_or(12).min(100)
    };
    let (page, next) = event_window(&rows, size, cursor);
    let details = list.details(db, page).await?;
    Ok(json!({"records":details,"total":rows.len(),"nextCursor":next,"sortKeys":{}}))
}

use crate::domain::{
    events::{
        dto::events_dtos::EventsFilterRequest,
        mapper::{activity_event::distance_meters, activity_event_detail::detail_number},
    },
    payments::service::event_checkout_pay::pending_event_join_ids,
};
use myscoutee_base::{
    common::bootstrap::Error,
    domain::accounts::{FriendshipReads, service::friendship_facts::FriendshipFacts},
};

fn param(v: &Option<String>) -> &str {
    v.as_deref().unwrap_or_default().trim()
}
fn visible_in_list(r: &Document, friends: &HashSet<String>) -> bool {
    root_event(r)
        && stored_status(r) == "A"
        && match text(r, "visibility") {
            "Invitation only" => false,
            "Friends only" => friends.contains(text(r, "creatorUserId")),
            _ => true,
        }
}

impl EventList {
    async fn filtered(
        &mut self,
        db: &Database,
        q: &EventsFilterRequest,
    ) -> std::result::Result<Vec<Document>, Error> {
        let kind = param(&q.filter);
        self.load(db, kind, true).await?;
        match kind {
            "my-events" | "drafts" => {
                return Ok(self.hosting(
                    kind == "drafts" || param(&q.hosting_publication_filter) == "drafts",
                ));
            }
            "invitations" => return Ok(self.invitations(db).await?),
            "trash" => return Ok(self.user_rows(kind)),
            "watchlist" => {
                if self.mapping.watched.is_empty() {
                    return Ok(vec![]);
                }
                let friends = FriendshipFacts(db).load_friend_ids(&self.uid).await?;
                return Ok(preferred_rows(
                    self.rows
                        .iter()
                        .filter(|r| {
                            self.mapping.watched.contains(source(r)) && visible_in_list(r, &friends)
                        })
                        .cloned(),
                ));
            }
            _ => {}
        }
        let rows = self.user_rows("items");
        let ticketed = distinct_ids(
            rows.iter()
                .filter(|r| r.get_bool("ticketing") == Ok(true))
                .map(source),
        );
        let unpaid = pending_event_join_ids(db, &self.uid, &ticketed).await?;
        let mut active = Vec::new();
        let mut pending = Vec::new();
        for r in rows {
            if self.admin(&r) || stored_status(&r) == "T" {
                continue;
            }
            let state = self.member_state(&r);
            let waiting = if state == "pending" {
                if self
                    .member_ids(&r, "invitedMemberUserIds")
                    .contains(&self.uid)
                {
                    continue;
                }
                true
            } else if state == "accepted"
                || self
                    .member_ids(&r, "acceptedMemberUserIds")
                    .contains(&self.uid)
            {
                r.get_bool("ticketing") == Ok(true) && unpaid.contains(source(&r))
            } else if self
                .member_ids(&r, "pendingRequestMemberUserIds")
                .contains(&self.uid)
            {
                true
            } else {
                continue;
            };
            if waiting || matches!(stored_status(&r), "UR" | "B") {
                pending.push(r)
            } else {
                active.push(r)
            }
        }
        if kind == "pending" {
            pending.extend(
                self.hosting(false)
                    .into_iter()
                    .filter(|r| matches!(stored_status(r), "UR" | "B")),
            );
            return Ok(pending);
        }
        if kind == "all" {
            active.extend(pending);
            active.extend(self.invitations(db).await?);
            active.extend(self.hosting(false));
            let mut seen = HashSet::new();
            active.retain(|r| seen.insert(source(r).to_owned()));
        }
        Ok(active)
    }
}

struct EventSortKey {
    start: i64,
    day: i64,
    distance: i32,
    boost: f64,
}
impl EventSortKey {
    fn new(r: &Document, user: &Document) -> Self {
        let start = sortable_date(text(r, "startAtIso"));
        Self {
            start,
            day: start.max(0) / 86400000 * 86400000,
            distance: distance_meters(user, r).unwrap_or(i32::MAX),
            boost: detail_number(r, "boost").max(0.),
        }
    }
}
pub async fn filter_events(
    db: &Database,
    user: &Document,
    q: &EventsFilterRequest,
) -> std::result::Result<Value, Error> {
    let mut list = EventList::new(user);
    let rows = list.filtered(db, q).await?;
    let calendar = matches!(param(&q.view), "week" | "month");
    let distance = param(&q.view) == "distance" || param(&q.sort) == "distance";
    let relevant = param(&q.secondary_filter) == "relevant";
    let past = param(&q.secondary_filter) == "past";
    let lower = sortable_date(param(&q.range_start));
    let mut upper = sortable_date(param(&q.range_end));
    if upper > 0 && param(&q.range_end).len() == 10 {
        upper += 86400000 - 1
    }
    let ranged = calendar && lower > 0 && lower <= upper;
    let now = time::OffsetDateTime::now_utc()
        .unix_timestamp_nanos()
        .div_euclid(1_000_000) as i64;
    let mut sorted = Vec::new();
    for row in rows {
        if !param(&q.campaign_id).is_empty()
            && row.get_str("campaignId").ok() != q.campaign_id.as_deref()
        {
            continue;
        }
        let end = list_end(&row);
        if (end < now) != past {
            continue;
        }
        let k = EventSortKey::new(&row, user);
        if ranged && (k.start > upper || end < lower) {
            continue;
        }
        sorted.push((row, k))
    }
    sorted.sort_by(|(x, a), (y, b)| {
        let primary = if distance {
            a.distance.cmp(&b.distance)
        } else if past {
            b.day.cmp(&a.day)
        } else {
            a.day.cmp(&b.day)
        };
        primary
            .then_with(|| {
                if relevant {
                    b.boost.total_cmp(&a.boost)
                } else {
                    std::cmp::Ordering::Equal
                }
            })
            .then_with(|| {
                if distance || relevant || past {
                    b.start.cmp(&a.start)
                } else {
                    a.start.cmp(&b.start)
                }
            })
            .then_with(|| source(x).encode_utf16().cmp(source(y).encode_utf16()))
    });
    let rows = sorted.into_iter().map(|(r, _)| r).collect::<Vec<_>>();
    let (page, next) = if calendar {
        (rows.as_slice(), None)
    } else {
        event_window(&rows, q.limit.unwrap_or(10), param(&q.cursor))
    };
    let items = list.details(db, page).await?;
    // The compact records inherit pending reasons, but only items expose the full checkout and avatar data.
    list.mapping.checkout.clear();
    list.mapping.avatars.clear();
    list.mapping.pending_reasons = items
        .iter()
        .filter_map(|e| Some((e.id.clone()?, e.pending_reason.clone()?)))
        .collect();
    let cards = page
        .iter()
        .map(|row| list.mapping.event(row.clone()))
        .collect::<Result<Vec<_>>>()?;
    Ok(json!({"records":cards,"total":rows.len(),"nextCursor":next,"items":items}))
}

impl EventList {
    async fn load_membership(&mut self, db: &Database, deleted: bool) -> Result<()> {
        self.load_membership_for(db, deleted, None).await
    }
    async fn load_membership_for(
        &mut self,
        db: &Database,
        deleted: bool,
        ids: Option<&[String]>,
    ) -> Result<()> {
        let mut filter = doc! {"ownerType":"event","userId":&self.uid};
        if let Some(keys) = ids {
            filter.insert("ownerId", doc! {"$in":keys});
        }
        let mut cursor = db
            .collection::<Document>("activityMembers")
            .find(filter)
            .projection(doc! {"ownerId":1,"status":1})
            .await?;
        while let Some(m) = cursor.try_next().await? {
            let id = text(&m, "ownerId");
            let state = status(&m);
            if !id.is_empty()
                && (matches!(state, "accepted" | "pending" | "I") || deleted && state == "deleted")
            {
                self.mapping.membership.insert(id.into(), state.into());
            }
        }
        Ok(())
    }
    async fn load_watches(&mut self, db: &Database) -> Result<()> {
        let mut watches = db
            .collection::<Document>(SUBSCRIPTIONS)
            .find(doc! {"userId":&self.uid})
            .projection(doc! {"eventId":1})
            .await?;
        while let Some(w) = watches.try_next().await? {
            let id = text(&w, "eventId");
            if !id.is_empty() {
                self.mapping.watched.insert(id.into());
            }
        }
        Ok(())
    }
}

use super::event_join::record_full;
use crate::{
    common::util::topic::normalize_topic,
    domain::{
        accounts::api::following_events::boundary,
        affinity::service::user_affinity_edge::viewer_weights,
        events::{dto::events_dtos::EventsExploreQuery, mapper::activity_event_detail::event_mode},
    },
};
use axum::http::StatusCode;
use time::OffsetDateTime;

fn explore_paged(q: &EventsExploreQuery) -> bool {
    q.limit.is_some()
        || q.friends_only.is_some()
        || q.open_spots_only.is_some()
        || [&q.order, &q.view, &q.cursor, &q.mode, &q.topic]
            .into_iter()
            .any(|v| !param(v).is_empty())
        || q.excluded_source_ids
            .as_ref()
            .is_some_and(|ids| !ids.is_empty())
}

impl EventList {
    async fn explore_rows(
        &mut self,
        db: &Database,
        paged: bool,
        followed: bool,
    ) -> std::result::Result<(Vec<Document>, HashSet<String>), Error> {
        let mut rows = self
            .find(
                db,
                doc! {"status":"A","generated":{"$ne":true},"sourceId":{"$exists":true,"$ne":""}},
                paged,
            )
            .await?;
        rows.retain(root_event);
        self.load_membership(db, false).await?;
        self.load_watches(db).await?;
        let states = load_card_states(db, &self.uid, &ids(&rows)).await?;
        self.mapping.checkout = states.results;
        self.mapping.pending_reasons = states.reasons;
        let friends = FriendshipFacts(db).load_friend_ids(&self.uid).await?;
        if !followed {
            let mut cursor=db.collection::<Document>("events").find(doc!{"admins":&self.uid,"workspaceGroupId":self.mapping.viewer.get("workspaceGroupId").cloned().unwrap_or(Bson::Null),"generated":{"$ne":true}}).projection(doc!{"sourceId":1}).await?;
            while let Some(row) = cursor.try_next().await? {
                self.tracked.insert(source(&row).to_owned());
            }
        }
        let mut preferred = HashMap::<String, Document>::new();
        for row in rows {
            let id = source(&row);
            if text(&row, "creatorUserId") == self.uid || !visible_in_list(&row, &friends) {
                continue;
            }
            if !followed && self.participating(&row) && !self.mapping.checkout.contains_key(id) {
                continue;
            }
            if preferred.get(id).is_none_or(|old| {
                myscoutee_base::domain::accounts::count(&row, "activity")
                    >= myscoutee_base::domain::accounts::count(old, "activity")
            }) {
                preferred.insert(id.to_owned(), row);
            }
        }
        Ok((preferred.into_values().collect(), friends))
    }
}

fn explore_key(
    r: &Document,
    user: &Document,
    weights: &HashMap<String, f64>,
    now: i64,
    order: &str,
    distance: bool,
) -> [i64; 4] {
    let k = EventSortKey::new(r, user);
    let gap = (detail_number(r, "affinity").max(0.).floor()
        - detail_number(user, "affinity").max(0.).round())
    .abs() as i64;
    let owner =
        first_non_blank([text(r, "creatorUserId"), text(r, "ownerUserId")]).unwrap_or_default();
    let score = detail_number(r, "boost") + weights.get(owner).copied().unwrap_or_default() * 100.
        - gap as f64 / 10000.;
    let rank = ((score * 1000000. + 0.5).floor() as i64).wrapping_neg();
    let rating = -((detail_number(r, "rating").max(0.) * 100.).round() as i64);
    let past = i64::from(list_end(r) < now);
    let d = i64::from(k.distance);
    if distance {
        return match order {
            "past-events" => [d, 1 - past, -k.start, gap],
            "top-rated" => [d, past, rating, k.start],
            "most-relevant" => [d, past, rank, k.start],
            _ => [d, past, k.start, gap],
        };
    }
    match order {
        "past-events" => [1 - past, -k.day, -k.start, d],
        "nearby" => [past, k.day, d, k.start],
        "top-rated" => [past, k.day, rating, k.start],
        "most-relevant" => [past, k.day, rank, k.start],
        _ => [past, k.day, k.start, d],
    }
}

pub async fn explore_events(
    db: &Database,
    user: &Document,
    q: &EventsExploreQuery,
) -> std::result::Result<Value, StatusCode> {
    let mode = param(&q.mode);
    if !matches!(mode, "" | "Mingle" | "Tournament" | "Casual") {
        return Err(StatusCode::BAD_REQUEST);
    }
    let storage = StatusCode::SERVICE_UNAVAILABLE;
    let paged = explore_paged(q);
    let followed = paged && q.followed_only == Some(true);
    let mut list = EventList::new(user);
    let (mut rows, friends) = list
        .explore_rows(db, paged, followed)
        .await
        .map_err(|_| storage)?;
    if !paged {
        rows.sort_by(event_order);
        let items = rows
            .into_iter()
            .map(|r| list.mapping.event(r))
            .collect::<Result<Vec<_>>>()
            .map_err(|_| storage)?;
        return Ok(json!(items));
    }
    let topic = normalize_topic(param(&q.topic));
    let order = param(&q.order);
    let distance = param(&q.view) == "distance";
    let excluded = q
        .excluded_source_ids
        .iter()
        .flatten()
        .map(|s| s.trim())
        .collect::<HashSet<_>>();
    let weights = if order == "most-relevant" {
        viewer_weights(db, &list.uid).await.map_err(|_| storage)?
    } else {
        HashMap::new()
    };
    let organizers = user
        .get_document("following")
        .ok()
        .map(|d| {
            profile_strings(d, "organizerIds")
                .into_iter()
                .collect::<HashSet<_>>()
        })
        .unwrap_or_default();
    let now = OffsetDateTime::now_utc();
    let mut keys = HashMap::<String, [i64; 4]>::new();
    rows.retain(|row| {
        let id = source(row);
        let creator = text(row, "creatorUserId");
        if excluded.contains(id) || !mode.is_empty() && mode != event_mode(text(row, "mode")) {
            return false;
        }
        if followed
            && (!organizers.contains(creator) || boundary(row, &list.uid, &friends, now).is_none())
        {
            return false;
        }
        if q.friends_only == Some(true)
            && !friends.contains(creator)
            && !profile_strings(row, "acceptedMemberUserIds")
                .iter()
                .any(|s| friends.contains(s))
        {
            return false;
        }
        if q.open_spots_only == Some(true) && record_full(row) {
            return false;
        }
        if !topic.is_empty()
            && !profile_strings(row, "topics")
                .iter()
                .any(|t| normalize_topic(t) == topic)
        {
            return false;
        }
        keys.insert(
            id.to_owned(),
            explore_key(
                row,
                user,
                &weights,
                now.unix_timestamp_nanos().div_euclid(1_000_000) as i64,
                order,
                distance,
            ),
        );
        true
    });
    rows.sort_by(|x, y| {
        keys[source(x)]
            .cmp(&keys[source(y)])
            .then_with(|| source(x).encode_utf16().cmp(source(y).encode_utf16()))
    });
    let (page, next) = event_window(&rows, q.limit.unwrap_or(10), param(&q.cursor));
    let page_keys = page
        .iter()
        .map(|r| (source(r), keys[source(r)]))
        .collect::<HashMap<_, _>>();
    let records = page
        .iter()
        .map(|r| list.mapping.event(r.clone()))
        .collect::<Result<Vec<_>>>()
        .map_err(|_| storage)?;
    Ok(json!({"records":records,"total":rows.len(),"nextCursor":next,"sortKeys":page_keys}))
}

pub(super) async fn calendar_items(
    db: &Database,
    user: &Document,
    now: time::OffsetDateTime,
) -> std::result::Result<Vec<Event>, axum::http::StatusCode> {
    use super::{calendar_export::calendar_active, event_slot_read_model::slot_parent};
    use crate::domain::events::{
        dto::events_dtos::EventSubEventsQuery,
        mapper::{activity_event_detail::event_detail, activity_event_sub_events::SlotQuery},
    };
    let storage = |_: mongodb::error::Error| axum::http::StatusCode::SERVICE_UNAVAILABLE;
    let mut list = EventList::new(user);
    list.load(db, "calendar", false).await.map_err(storage)?;
    let parents: Vec<_> = preferred_rows(list.rows.clone())
        .into_iter()
        .filter(|row| slot_parent(row) && calendar_active(row))
        .collect();
    let mut stored = HashMap::new();
    if !parents.is_empty() {
        let slots = list
            .find(db, doc! {"parentEventId":{"$in":ids(&parents)}}, false)
            .await
            .map_err(storage)?;
        for row in preferred_rows(slots) {
            if !text(&row, "eventType").eq_ignore_ascii_case("tournament-room") {
                stored.insert(source(&row).to_owned(), row);
            }
        }
    }
    let start = list.rows.len();
    for parent in parents {
        let id = source(&parent);
        let organizer = first_non_blank([
            text(&parent, "organizerUserId"),
            text(&parent, "creatorUserId"),
        ])
        .unwrap_or_default();
        let detail = event_detail(parent.clone(), false, "A", false).map_err(storage)?;
        let mut cursor = None;
        loop {
            let query = SlotQuery::new(
                EventSubEventsQuery {
                    user_id: Some(list.uid.clone()),
                    event_id: Some(id.into()),
                    order: Some("upcoming".into()),
                    page_size: Some(240),
                    cursor,
                    ..Default::default()
                },
                now,
            )?;
            let page = query.page(id, &detail);
            for slot in page.slots {
                let Some(sid) = slot
                    .slot_source_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                else {
                    continue;
                };
                let data = stored.get(sid).unwrap_or(&parent);
                let mut row = doc! {"sourceId":sid,"parentEventId":id,"eventType":"slot","startAtIso":slot.start_at,"endAtIso":slot.end_at,"organizerUserId":organizer};
                for key in [
                    "status",
                    "moderationStatus",
                    "cancelledAtIso",
                    "creatorUserId",
                    "ownerUserId",
                    "title",
                    "location",
                    "admins",
                ] {
                    if let Some(v) = data.get(key) {
                        row.insert(key, v.clone());
                    }
                }
                list.rows.push(row);
            }
            cursor = page.next_cursor.filter(|v| !v.trim().is_empty());
            if cursor.is_none() {
                break;
            }
        }
    }
    // Resolve each slot against its own roster.
    list.snapshots(db).await.map_err(storage)?;
    let mut candidates = list.rows.split_off(start);
    candidates.extend(
        list.user_rows("items")
            .into_iter()
            .filter(|row| row.get_bool("slotsEnabled") != Ok(true)),
    );
    candidates.sort_by(event_order);
    candidates
        .into_iter()
        .map(|r| list.mapping.event(r).map_err(storage))
        .collect()
}

// An upload needs only its referenced events. Do not fetch checkout, chat or full roster data.
pub async fn feed_event_options(
    db: &Database,
    user: &Document,
    ids: Option<&[String]>,
) -> std::result::Result<Vec<crate::domain::content::dto::photo_feed_dtos::FeedEventOption>, Error>
{
    use crate::domain::content::dto::photo_feed_dtos::FeedEventOption;
    use myscoutee_base::domain::{accounts::count, media::dto::ImageEventReference};
    let mut filter = doc! {"workspaceGroupId":user.get("workspaceGroupId"),"status":"A","generated":{"$ne":true}};
    if let Some(keys) = ids {
        filter.insert("sourceId", doc! {"$in":keys});
    }
    let mut rows=db.collection::<Document>("events").find(filter).projection(doc!{"sourceId":1,"activity":1,"startAtIso":1,"visibility":1,"status":1,"eventType":1,"generated":1,"parentEventId":1,"admins":1,"creatorUserId":1,"creatorName":1,"title":1,"imageUrl":1,"location":1}).await?;
    let mut viewer = EventList::new(user);
    let mut loaded = false;
    let mut friends = None;
    let mut preferred = HashMap::<String, Document>::new();
    while let Some(e) = rows.try_next().await? {
        let id = source(&e);
        if id.is_empty() || !root_event(&e) {
            continue;
        }
        let visibility = text(&e, "visibility");
        if matches!(visibility, "Invitation only" | "Friends only") && !viewer.admin(&e) {
            if !loaded {
                viewer.load_membership_for(db, true, ids).await?;
                loaded = true;
            }
            if !viewer.mapping.membership.contains_key(id) {
                if visibility == "Invitation only" {
                    continue;
                }
                if friends.is_none() {
                    friends = Some(FriendshipFacts(db).load_friend_ids(&viewer.uid).await?);
                }
                if !friends.as_ref().is_some_and(|f| visible_in_list(&e, f)) {
                    continue;
                }
            }
        }
        if preferred
            .get(id)
            .is_none_or(|old| count(&e, "activity") >= count(old, "activity"))
        {
            preferred.insert(id.into(), e);
        }
    }
    let mut out: Vec<_> = preferred
        .into_iter()
        .map(|(id, e)| FeedEventOption {
            event: ImageEventReference {
                id,
                title: text(&e, "title").into(),
                organizer_id: text(&e, "creatorUserId").into(),
                organizer_name: text(&e, "creatorName").into(),
                location: text(&e, "location").into(),
            },
            image_url: text(&e, "imageUrl").into(),
            start_at_iso: text(&e, "startAtIso").into(),
        })
        .collect();
    if ids.is_none() {
        out.sort_by(|a, b| {
            b.start_at_iso
                .cmp(&a.start_at_iso)
                .then_with(|| a.event.id.cmp(&b.event.id))
        });
    }
    Ok(out)
}
