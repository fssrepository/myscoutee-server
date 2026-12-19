use super::activities_members::text;
use crate::domain::events::{
    document::activity_event::{has_leaderboard, is_tournament_stage, stage_status},
    dto::events_dtos::EventStageActionRequest,
};
use mongodb::bson::{Bson, Document, doc};
use myscoutee_base::{common::sortable_date, domain::accounts::count};
use serde_json::{Value, json};

struct StageTarget {
    action: String,
    status: &'static str,
    reason: String,
}

fn resolve_stage_index(items: &[Bson], id: &str, index: Option<i32>) -> Option<usize> {
    let id = id.trim();
    if !id.is_empty()
        && let Some(i) = items
            .iter()
            .position(|v| v.as_document().is_some_and(|s| text(s, "id") == id))
    {
        return Some(i);
    }
    usize::try_from(index?).ok().filter(|i| *i < items.len())
}
fn can_reopen_scores(items: &[Bson], index: usize) -> bool {
    items
        .iter()
        .skip(index + 1)
        .filter_map(Bson::as_document)
        .filter(|s| is_tournament_stage(s) && (has_leaderboard(s) || count(s, "capacityMax") > 0))
        .all(|s| {
            stage_status(s) == "RS"
                || stage_status(s) == "A"
                    && text(s, "stageStatusUpdatedAt").is_empty()
                    && text(s, "stageFinalizedAt").is_empty()
        })
}

impl StageTarget {
    fn new(request: &EventStageActionRequest) -> Option<Self> {
        let action = request.action.as_deref()?.trim();
        let (status, reason) = match action {
            "start-tournament" => ("A", "tournament-started"),
            "close-stage" => ("SR", "stage-closed"),
            "finalize-stage" => ("F", "stage-finalized"),
            "reopen-scores" => ("SR", "scores-reopened"),
            "suspend-tournament" => ("S", "manual-suspension"),
            "resume-tournament" => ("SR", "manual-resume"),
            _ => return None,
        };
        Some(Self {
            action: action.to_owned(),
            status,
            reason: request
                .reason
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(reason)
                .to_owned(),
        })
    }
    fn allowed(&mut self, items: &[Bson], index: usize, now: i64) -> bool {
        let Some(stage) = items.get(index).and_then(Bson::as_document) else {
            return false;
        };
        let status = stage_status(stage);
        let (start, end) = (
            sortable_date(text(stage, "startAt")),
            sortable_date(text(stage, "endAt")),
        );
        match self.action.as_str() {
            "start-tournament" => status == "E" || status == "RS" && start > 0 && start <= now,
            "close-stage" => status == "E" || matches!(status, "A" | "RS") && end > 0 && end <= now,
            "finalize-stage" => status == "SR",
            "reopen-scores" => status == "F" && can_reopen_scores(items, index),
            "suspend-tournament" => status == "A" && start > 0 && start <= now && now <= end,
            "resume-tournament" => {
                if end <= 0 || end > now {
                    self.status = "A"
                }
                status == "S"
            }
            _ => false,
        }
    }
    fn apply(&self, stage: &mut Document, actor: &str, now: &str) {
        let finalized = stage_status(stage) == "F";
        let mut revision = count(stage, "stageResultRevision") as i32;
        if revision == 0 && finalized {
            revision = 1
        }
        if self.status == "F" && !finalized {
            revision = revision.wrapping_add(1)
        }
        stage.extend(doc!{"stageStatus":self.status,"stageStatusReason":&self.reason,"stageStatusUpdatedAt":now,
 "stageFinalizedAt":(self.status=="F").then_some(now),"stageFinalizedByUserId":(self.status=="F").then_some(actor),"stageResultRevision":revision});
    }
    fn result(&self, owner: &str, stage: &Document, index: usize, auto: Option<bool>) -> Value {
        let status = text(stage, "stageStatus");
        json!({"sourceId":owner,"subEventId":text(stage,"id"),"subEventIndex":index,"action":self.action,
 "autoInviter":auto,"stageResultRevision":stage.get("stageResultRevision"),"stageStatus":if status.is_empty(){"RS"}else{status},
 "stageStatusReason":text(stage,"stageStatusReason"),"stageStatusUpdatedAt":text(stage,"stageStatusUpdatedAt"),"stageFinalizedAt":text(stage,"stageFinalizedAt"),"stageFinalizedByUserId":text(stage,"stageFinalizedByUserId")})
    }
}

use super::{
    event_cancellation::EventAction, event_ownership::stored_status,
    event_slot_read_model::generated_slot,
};
use crate::domain::{
    access::security::member_policy_facts::event_member_allowed,
    events::{
        dto::events_dtos::EventSubEventsQuery,
        mapper::{
            activity_event_detail::event_detail,
            activity_event_sub_events::{SlotQuery, runtime_stages, stage_records},
        },
    },
};
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{Database, error::Result as DbResult};
use myscoutee_base::common::{first_non_blank, iso, parse_exact_instant};
use std::collections::HashMap;
use time::OffsetDateTime;
const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;

pub struct StageChange {
    parent: EventAction,
    pub owner: String,
    index: usize,
    items: Vec<Bson>,
    target: StageTarget,
    generated: bool,
    pub allowed: bool,
    now: String,
}
impl StageChange {
    pub async fn prepare(
        db: &Database,
        user: &Document,
        req: &EventStageActionRequest,
    ) -> Result<Option<Self>, StatusCode> {
        let id = req.source_id.as_deref().unwrap_or_default().trim();
        let slot = req.slot_source_id.as_deref().unwrap_or_default().trim();
        let Some(mut target) = StageTarget::new(req).filter(|_| !id.is_empty()) else {
            return Ok(None);
        };
        if !event_member_allowed(db, "event.stage.action", id, user)
            .await
            .map_err(|_| STORAGE)?
        {
            return Err(StatusCode::FORBIDDEN);
        }
        let Some(mut parent) = EventAction::prepare(db, user, id)
            .await?
            .filter(|a| a.admin)
        else {
            return Ok(None);
        };
        let Some(row)=db.collection::<Document>("events").find_one(doc!{"_id":parent.event.get("_id"),"sourceId":id,"workspaceGroupId":user.get("workspaceGroupId")}).await.map_err(|_|STORAGE)? else{return Ok(None)};
        parent.event = row;
        let now = OffsetDateTime::now_utc();
        let mut items = if slot.is_empty() {
            runtime_stages(&parent.event)
        } else {
            parent.stage_slot(db, slot, now).await
        }
        .map_err(|_| STORAGE)?;
        let Some(index) = resolve_stage_index(
            &items,
            req.sub_event_id.as_deref().unwrap_or_default(),
            req.sub_event_index,
        ) else {
            return Ok(None);
        };
        if items[index].as_document().is_none() {
            return Ok(None);
        }
        let owner = if slot.is_empty() { id } else { slot }.to_owned();
        apply_runtime_status(db, &owner, &mut items)
            .await
            .map_err(|_| STORAGE)?;
        let generated = !slot.is_empty()
            || !parent
                .event
                .get_array("subEvents")
                .is_ok_and(|v| !v.is_empty());
        let allowed = target.allowed(
            &items,
            index,
            (now.unix_timestamp_nanos() / 1_000_000) as i64,
        );
        Ok(Some(Self {
            parent,
            owner,
            index,
            items,
            target,
            generated,
            allowed,
            now: iso(now),
        }))
    }
    pub fn result(&self) -> Value {
        let auto = if self.allowed && self.target.action == "start-tournament" {
            Some(false)
        } else {
            self.parent.event.get_bool("autoInviter").ok()
        };
        self.target.result(
            &self.owner,
            self.items[self.index]
                .as_document()
                .expect("prepared stage"),
            self.index,
            auto,
        )
    }
}

impl EventAction {
    async fn stage_slot(
        &self,
        db: &Database,
        slot: &str,
        now: OffsetDateTime,
    ) -> DbResult<Vec<Bson>> {
        let mut rows = db
            .collection::<Document>("events")
            .find(doc! {"sourceId":slot})
            .await?;
        while let Some(row) = rows.try_next().await? {
            if !generated_slot(&row) {
                continue;
            }
            if text(&row, "parentEventId") != self.id
                || row.get("workspaceGroupId") != self.event.get("workspaceGroupId")
            {
                return Ok(vec![]);
            }
            if let Ok(stages) = row.get_array("subEvents")
                && !stages.is_empty()
            {
                return Ok(stages.clone());
            }
            let status = stored_status(&row).to_owned();
            let selected = event_detail(row, false, &status, false)?;
            if let Ok(q) = SlotQuery::new(EventSubEventsQuery::default(), now)
                && let Some(candidate) = q.page(&self.id, &selected).slots.first()
            {
                return stage_records(&candidate.sub_event_items);
            }
            break;
        }
        let parent = event_detail(self.event.clone(), true, stored_status(&self.event), false)?;
        let day = slot
            .strip_prefix(&format!("{}:slot:", self.id))
            .and_then(|tail| tail.split_once(':'))
            .and_then(|(_, raw)| parse_exact_instant(raw))
            .map(|d| d.date().to_string());
        for order in ["upcoming", "past"] {
            let req = EventSubEventsQuery {
                view: Some("day".into()),
                order: Some(order.into()),
                range_start: day.clone(),
                range_end: day.clone(),
                ..Default::default()
            };
            if let Ok(q) = SlotQuery::new(req, now) {
                for candidate in q.page(&self.id, &parent).slots {
                    if candidate.id == slot || candidate.slot_source_id.as_deref() == Some(slot) {
                        return stage_records(&candidate.sub_event_items);
                    }
                }
            }
        }
        Ok(vec![])
    }
}

pub(super) type StageRuntimes = HashMap<String, HashMap<String, Document>>;
pub(super) async fn load_stage_runtimes(db: &Database, ids: &[String]) -> DbResult<StageRuntimes> {
    let mut states = StageRuntimes::new();
    if ids.is_empty() {
        return Ok(states);
    }
    let mut rows = db
        .collection::<Document>("activitySubEventStageRuntime")
        .find(doc! {"ownerId":{"$in":ids.to_vec()},"status":{"$ne":"D"}})
        .await?;
    while let Some(row) = rows.try_next().await? {
        let owner = text(&row, "ownerId");
        let id = text(&row, "subEventId");
        if !owner.is_empty() && !id.is_empty() {
            states
                .entry(owner.to_owned())
                .or_default()
                .insert(id.to_owned(), row);
        }
    }
    Ok(states)
}
async fn apply_runtime_status(db: &Database, owner: &str, items: &mut [Bson]) -> DbResult<()> {
    let states = load_stage_runtimes(db, &[owner.to_owned()]).await?;
    overlay_stage_status(&states, owner, items);
    Ok(())
}
pub(super) fn overlay_stage_status(all: &StageRuntimes, owner: &str, items: &mut [Bson]) {
    let Some(states) = all.get(owner) else { return };
    for stage in items.iter_mut().filter_map(Bson::as_document_mut) {
        let id = text(stage, "id");
        let Some(runtime) = states.get(id).filter(|_| !id.is_empty()) else {
            continue;
        };
        for k in [
            "stageStatus",
            "stageStatusReason",
            "stageStatusUpdatedAt",
            "stageFinalizedAt",
            "stageFinalizedByUserId",
        ] {
            let s = first_non_blank([text(runtime, k), text(stage, k)])
                .unwrap_or_default()
                .to_owned();
            stage.insert(k, s);
        }
        if !matches!(runtime.get("stageResultRevision"), None | Some(Bson::Null)) {
            stage.insert(
                "stageResultRevision",
                count(runtime, "stageResultRevision") as i32,
            );
        }
    }
}

use super::{activities_members::member_id, activities_resources::stage_metadata};
use crate::domain::{
    affinity::service::affinity_recompute_task::event_changed,
    email::service::scheduled_message_task::sync_event_stage_reminders,
    events::{
        algorithm::tournament_group_count_policy::count_for_incoming,
        document::activity_event::tournament_current_stage,
    },
};
use myscoutee_base::common::distinct_ids;

pub(super) fn stage_group_count(event: &Document, stage: &Document) -> DbResult<i32> {
    let mut stages = runtime_stages(event)?;
    if stages.is_empty() {
        stages.push(stage.clone().into());
    }
    let id = text(stage, "id");
    let mut incoming = count(event, "capacityMax") as i32;
    for row in stages.iter().filter_map(Bson::as_document) {
        let groups = count_for_incoming(
            count(row, "tournamentGroupCapacityMin") as i32,
            count(row, "tournamentGroupCapacityMax") as i32,
            incoming,
            count(row, "capacityMax") as i32,
        );
        if !id.is_empty() && text(row, "id") == id {
            return Ok(groups);
        }
        if groups > 0 && is_tournament_stage(row) {
            incoming = groups.wrapping_mul(count(row, "tournamentAdvancePerGroup") as i32)
        }
    }
    Ok(0)
}

async fn runtime_group_count(
    db: &Database,
    runtime: Option<&Document>,
    stage: &str,
    automatic: i32,
) -> DbResult<i32> {
    let Some(row) = runtime else {
        return Ok(automatic);
    };
    let ids = db
        .collection::<Document>("activitySubEventGroups")
        .distinct(
            "groupId",
            doc! {"ownerId":member_id(row),"status":{"$ne":"D"}},
        )
        .await?;
    Ok(total_group_count(
        stage,
        automatic,
        ids.iter().filter_map(Bson::as_str),
    ))
}
pub(super) fn total_group_count<'a>(
    stage: &str,
    automatic: i32,
    ids: impl IntoIterator<Item = &'a str>,
) -> i32 {
    let mut total = automatic;
    let prefix = format!("{stage}:group:");
    for id in distinct_ids(ids) {
        if let Some(s) = id.strip_prefix(&prefix)
            && let Ok(n) = s.parse::<i32>()
            && n > 0
            && n <= automatic
            && n.to_string() == s
        {
            continue;
        }
        total += 1;
    }
    total
}

impl StageChange {
    async fn save_runtime(&self, db: &Database) -> Result<(), StatusCode> {
        let stage = self.items[self.index].as_document().ok_or(STORAGE)?;
        let id = text(stage, "id");
        if id.is_empty() {
            return Ok(());
        }
        let automatic = stage_group_count(&self.parent.event, stage).map_err(|_| STORAGE)?;
        let collection = db.collection::<Document>("activitySubEventStageRuntime");
        let current = collection
            .find_one(doc! {"ownerId":&self.owner,"subEventId":id})
            .await
            .map_err(|_| STORAGE)?;
        let groups = runtime_group_count(db, current.as_ref(), id, automatic)
            .await
            .map_err(|_| STORAGE)?;
        let mut patch = doc! {"ownerId":&self.owner,"subEventId":id,"updatedUser":&self.parent.actor,"updatedDate":&self.now,"stageResultRevision":stage.get("stageResultRevision"),"groupsCount":groups};
        for key in [
            "stageStatus",
            "stageStatusReason",
            "stageStatusUpdatedAt",
            "stageFinalizedAt",
            "stageFinalizedByUserId",
        ] {
            patch.insert(key, text(stage, key));
        }
        stage_metadata(
            &mut patch,
            current.as_ref().unwrap_or(&Document::new()),
            &self.owner,
            id,
            &self.parent.actor,
            &self.now,
        );
        save_stage_record(
            &collection,
            current.as_ref().unwrap_or(&Document::new()),
            patch,
        )
        .await
        .map(|_| ())
    }
    pub async fn save(&mut self, db: &Database) -> Result<(), StatusCode> {
        if !self.allowed {
            return Ok(());
        }
        let stage = self.items[self.index].as_document_mut().ok_or(STORAGE)?;
        let id = text(stage, "id").to_owned();
        self.target.apply(stage, &self.parent.actor, &self.now);
        if self.generated {
            self.save_runtime(db).await?;
            if self.target.action != "start-tournament" {
                return event_changed(db, &self.parent.id, &self.parent.actor)
                    .await
                    .map_err(|_| STORAGE);
            }
        }
        self.parent
            .save_stage_copies(db, |row, _| {
                let mut fields = Document::new();
                if !self.generated {
                    let Ok(mut items) = row.get_array("subEvents").cloned() else {
                        return fields;
                    };
                    let Some(index) = resolve_stage_index(&items, &id, Some(self.index as i32))
                    else {
                        return fields;
                    };
                    let Some(local) = items[index].as_document_mut() else {
                        return fields;
                    };
                    self.target.apply(local, &self.parent.actor, &self.now);
                    fields.insert("currentStage", tournament_current_stage(&items));
                    fields.insert("subEvents", items);
                }
                if self.target.action == "start-tournament" {
                    fields.insert("autoInviter", false);
                    if self.index == 0 && self.owner == self.parent.id {
                        fields.insert("visibility", "Invitation only");
                    }
                }
                fields
            })
            .await?;
        self.parent.event = db
            .collection::<Document>("events")
            .find_one(doc! {"_id":self.parent.event.get("_id")})
            .await
            .map_err(|_| STORAGE)?
            .ok_or(STORAGE)?;
        sync_event_stage_reminders(db, &self.parent.event, &self.parent.actor)
            .await
            .map_err(|_| STORAGE)?;
        if !self.generated {
            if let Ok(items) = self.parent.event.get_array("subEvents")
                && let Some(index) = resolve_stage_index(items, &id, Some(self.index as i32))
            {
                self.items = items.clone();
                self.index = index;
            }
            self.save_runtime(db).await?;
        }
        Ok(())
    }
}

pub(super) async fn save_stage_record(
    collection: &mongodb::Collection<Document>,
    row: &Document,
    mut patch: Document,
) -> Result<String, StatusCode> {
    if !row.is_empty() {
        let result = collection
            .update_one(
                doc! {"_id":row.get("_id"),"updatedDate":row.get("updatedDate")},
                doc! {"$set":patch},
            )
            .await
            .map_err(|_| STORAGE)?;
        if result.matched_count == 0 {
            return Err(StatusCode::CONFLICT);
        }
        return Ok(member_id(row));
    }
    let id = mongodb::bson::oid::ObjectId::new();
    patch.insert("_id", id);
    if let Err(e) = collection.insert_one(patch).await {
        return Err(
            if matches!(e.kind.as_ref(),mongodb::error::ErrorKind::Write(mongodb::error::WriteFailure::WriteError(w)) if w.code==11000)
            {
                StatusCode::CONFLICT
            } else {
                STORAGE
            },
        );
    }
    Ok(id.to_hex())
}

use super::{
    activities_event_leaderboard::{BoardView, read_leaderboard, stage_event_members},
    event_invite_notification::StageNotice,
    event_scheduler_groups::stage_participants,
};
use crate::domain::events::dto::event_leaderboard_dtos::EventLeaderboardState;
use myscoutee_base::domain::{
    accounts::profile_strings,
    notifications::{NotificationDelivery, NotificationIntent},
};
use std::collections::{BTreeMap, HashSet};

type Payload = BTreeMap<String, String>;

#[derive(Default)]
pub struct StageDelivery {
    pub event_id: String,
    pub actor: String,
    pub stage_id: String,
    pub action: String,
    pub status: String,
    pub chat: String,
    pub messages: Vec<NotificationIntent>,
}

impl StageDelivery {
    pub async fn notify(&self, outbox: &impl NotificationDelivery) -> Result<(), StatusCode> {
        for message in &self.messages {
            outbox.enqueue(message).await.map_err(|_| STORAGE)?;
        }
        Ok(())
    }
}

fn final_winners(state: &EventLeaderboardState) -> (Vec<String>, String) {
    let mut ids = Vec::new();
    let mut names = HashMap::new();
    for g in &state.groups {
        for (id, name) in g
            .members
            .iter()
            .map(|m| (&m.member_id, &m.member_name))
            .chain(g.score_rows.iter().map(|r| (&r.member_id, &r.member_name)))
            .chain(g.fifa_rows.iter().map(|r| (&r.member_id, &r.member_name)))
        {
            names.entry(id.as_str()).or_insert(name.as_str());
        }
        let n = g.advance_per_group.max(1) as usize;
        if !g.advancing_member_ids.is_empty() {
            ids.extend(g.advancing_member_ids.iter().map(String::as_str));
        } else if !g.fifa_rows.is_empty() {
            ids.extend(
                g.fifa_rows
                    .iter()
                    .filter(|r| r.participant_state == "A")
                    .take(n)
                    .map(|r| r.member_id.as_str()),
            );
        } else {
            ids.extend(
                g.score_rows
                    .iter()
                    .filter(|r| r.participant_state == "A")
                    .take(n)
                    .map(|r| r.member_id.as_str()),
            );
        }
    }
    let ids = distinct_ids(ids);
    let labels = distinct_ids(ids.iter().map(|id| {
        names
            .get(id.as_str())
            .copied()
            .filter(|s| !s.is_empty())
            .unwrap_or(id)
    }));
    let summary = match labels.len() {
        0 => "Results are ready".to_owned(),
        1 => format!("Winner: {}", labels[0]),
        2 | 3 => format!("Winners: {}", labels.join(", ")),
        n => format!("Winners: {} and {} more", labels[..3].join(", "), n - 3),
    };
    (
        ids,
        format!("The tournament has been finalized. {summary}."),
    )
}

fn stage_payload(event: &Document, stage: &Document) -> DbResult<Payload> {
    let mut index = 0;
    let mut total = 0;
    for row in runtime_stages(event)?.iter().filter_map(Bson::as_document) {
        if !is_tournament_stage(row) || count(row, "capacityMax") == 0 && !has_leaderboard(row) {
            continue;
        }
        total += 1;
        if index == 0 && !text(row, "id").is_empty() && text(row, "id") == text(stage, "id") {
            index = total;
        }
    }
    let mut payload = Payload::from([
        ("stageIndex".into(), index.max(1).to_string()),
        ("stageTotal".into(), total.max(1).to_string()),
    ]);
    let rev = count(stage, "stageResultRevision");
    if rev > 1 {
        payload.insert("stageResultRevision".into(), rev.to_string());
    }
    Ok(payload)
}
pub(super) fn stage_labels(base: &Payload, key: &str, tone: &str) -> Payload {
    let mut p = base.clone();
    p.insert(
        "notification_title_key".into(),
        format!("notification.event.{key}.title"),
    );
    p.insert(
        "notification_message_key".into(),
        format!("notification.event.{key}.message"),
    );
    if !tone.is_empty() {
        p.insert("notification_tone".into(), tone.into());
    }
    p
}

impl StageChange {
    pub async fn delivery(
        &self,
        db: &Database,
        _user: &Document,
    ) -> Result<StageDelivery, StatusCode> {
        if !self.allowed {
            return Ok(StageDelivery::default());
        }
        let a = &self.parent;
        let stage = self.items[self.index].as_document().ok_or(STORAGE)?;
        let id = text(stage, "id");
        let title = first_non_blank([text(stage, "name"), id]).unwrap_or("Stage");
        let action = self.target.action.as_str();
        let mut d = StageDelivery {
            event_id: a.id.clone(),
            actor: a.actor.clone(),
            action: action.into(),
            status: self.target.status.into(),
            stage_id: if id.is_empty() {
                self.index.to_string()
            } else {
                id.into()
            },
            ..Default::default()
        };
        let admins = distinct_ids(
            profile_strings(&a.before, "admins")
                .iter()
                .map(String::as_str)
                .chain(std::iter::once(text(&a.event, "creatorUserId"))),
        );
        let audience = if self.owner != a.id && matches!(self.target.status, "SR" | "S") {
            stage_event_members(db, &self.owner)
                .await
                .map_err(|_| STORAGE)?
        } else {
            distinct_ids(
                admins
                    .iter()
                    .chain(profile_strings(&a.before, "acceptedMemberUserIds").iter())
                    .map(String::as_str),
            )
        };
        let notice = StageNotice {
            event: &a.event,
            stage: title,
            action,
        };
        let mut send = |actor: &str,
                        kind: &str,
                        scope: &str,
                        to: Vec<String>,
                        subject: String,
                        body: String,
                        payload: Payload| {
            if !to.is_empty() {
                d.messages
                    .push(notice.message(actor, kind, scope, to, subject, body, payload));
            }
        };
        if action == "resume-tournament" {
            d.chat = format!("Tournament review resumed at {title}.");
        }
        if matches!(action, "start-tournament" | "reopen-scores") || self.target.status == "F" {
            let mut payload = stage_payload(&a.event, stage).map_err(|_| STORAGE)?;
            let view = if self.target.status == "F" && self.index + 1 == self.items.len() {
                BoardView::Tournament
            } else {
                BoardView::Audience
            };
            let state = read_leaderboard(db, &self.owner, id, view)
                .await
                .map_err(|_| STORAGE)?;
            let participants = if !state.groups.is_empty() {
                stage_participants(&state)
            } else if self.owner == a.id {
                audience
            } else {
                stage_event_members(db, &self.owner)
                    .await
                    .map_err(|_| STORAGE)?
            };
            let others = participants
                .iter()
                .filter(|uid| **uid != a.actor)
                .cloned()
                .collect();
            match action {
                "start-tournament" => {
                    payload.insert("notification_avatar_tone".into(), "stage".into());
                    payload.insert("notification_avatar_icon".into(), "emoji_events".into());
                    send(
                        &a.actor,
                        "event-tournament-started",
                        "event-participants",
                        others,
                        format!("{title} started"),
                        format!("{title} has started. Groups are ready."),
                        stage_labels(&payload, "stage.started", ""),
                    );
                    d.chat = format!("The tournament has started at {title}.");
                }
                "reopen-scores" => {
                    send(
                        &a.actor,
                        "event-stage-scores-under-review",
                        "event-stage-participants",
                        others,
                        format!("{title} scores under review"),
                        format!("{title} scores were reopened and are under review."),
                        stage_labels(&payload, "stage.scores-under-review", "info"),
                    );
                    d.chat = format!("Scores for {title} were reopened.");
                }
                _ => {
                    send(
                        &a.actor,
                        "event-stage-finalized",
                        "event-stage-participants",
                        others,
                        format!("{title} finalized"),
                        format!("{title} has been finalized."),
                        stage_labels(&payload, "stage.finalized", "info"),
                    );
                    d.chat = format!("{title} was finalized.");
                    if self.index + 1 == self.items.len() {
                        let (mut winners, chat) = final_winners(&state);
                        d.chat = chat;
                        let mut recipients: HashSet<_> = participants.iter().cloned().collect();
                        winners.retain(|uid| recipients.remove(uid));
                        if !winners.is_empty() {
                            let rest = participants
                                .into_iter()
                                .filter(|uid| recipients.contains(uid))
                                .collect();
                            for (k, v) in [
                                ("eventScope", "tournament-outcome"),
                                ("senderName", "MyScoutee System"),
                                ("tournamentComplete", "true"),
                                ("notification_avatar_tone", "stage"),
                                ("notification_avatar_icon", "emoji_events"),
                            ] {
                                payload.insert(k.into(), v.into());
                            }
                            send(
                                "scheduler",
                                "event-tournament-won",
                                "event-tournament-winners",
                                winners,
                                "Won the tournament".into(),
                                format!("You won in {title}."),
                                stage_labels(&payload, "tournament.won", "success"),
                            );
                            send(
                                "scheduler",
                                "event-tournament-not-won",
                                "event-tournament-non-winners",
                                rest,
                                "Did not win the tournament".into(),
                                format!("You did not win in {title}."),
                                stage_labels(&payload, "tournament.not-won", "warning"),
                            );
                        }
                    }
                }
            }
        } else if self.target.status == "SR" {
            send(
                &a.actor,
                "event-stage-review",
                "event-admins",
                admins,
                "Tournament scores need review".into(),
                format!("{title} is closed. Please fill scores and finalize the stage."),
                Payload::new(),
            );
            send(
                &a.actor,
                "event-stage-closed",
                "event-participants",
                audience,
                "Tournament stage closed".into(),
                format!("{title} is closed while scores are reviewed."),
                Payload::new(),
            );
            if d.chat.is_empty() {
                d.chat = format!("{title} was closed for score review.");
            }
        } else if self.target.status == "S" {
            send(
                &a.actor,
                "event-tournament-suspended",
                "event-participants",
                audience,
                "Tournament suspended".into(),
                format!("{title} is paused while the organizers review it."),
                Payload::new(),
            );
            d.chat = format!("The tournament was suspended at {title}.");
        }
        Ok(d)
    }
}
