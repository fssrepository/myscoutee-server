use super::{
    activities_event_leaderboard::owner_roster_fields,
    activities_members::sync_accepted_owner_members,
    activity_tournament_group_counter::sync_tournament_parent,
    event_scheduler::plan_marker_key,
    event_scheduler_rooms::{TOURNAMENT_IMAGE, exact_membership},
    event_stage_action::stage_labels,
};
use super::{
    activities_event_leaderboard::{
        BoardView, generated_groups, group_owner, load_owner_rosters, read_leaderboard, room_owner,
    },
    activities_members::{ordered_accepted_ids, text},
    event_ownership::stored_status,
    event_scheduler::{record_plan_marker, scheduler_events, user_fingerprint},
    event_scheduler_review::scheduled_tournament_stage,
    event_scheduler_rooms::{ROOM_SENDER, RoomAssignment, materialize_room},
    event_stage_action::{StageRuntimes, load_stage_runtimes, overlay_stage_status},
};
use crate::domain::events::algorithm::r#gen::event_generator_by_random::GroupPlan;
use crate::domain::{
    affinity::{
        api::campaign_graphs::GraphSnapshot,
        service::user_affinity_edge::{campaign_graphs, relevant_graph},
    },
    chat::service::resource_conversation::{ensure_initial_system_message, sync_main_event_chat},
    events::{
        algorithm::{
            r#gen::event_generator_by_random::{GroupTarget, generate_targets},
            stable_group_planner::{GroupRange, StableGroupPlanner},
        },
        document::activity_event::stage_status,
        dto::event_leaderboard_dtos::EventLeaderboardState,
        mapper::activity_event_sub_events::runtime_stages,
    },
    groups::{api::base_groups::BASE_IDS, service::group_directory::workspaces},
};
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
    error::{Error, Result as DbResult},
};
use myscoutee_base::{
    common::iso,
    domain::notifications::{NotificationDelivery, Outbox},
};
use myscoutee_base::{
    common::{distinct_ids, first_non_blank},
    domain::{accounts::count, chat::service::chat::Chats, notifications::NotificationIntent},
};
use std::collections::BTreeMap;
use std::collections::{HashMap, HashSet};
use time::OffsetDateTime;
fn storage(_: Error) -> StatusCode {
    StatusCode::SERVICE_UNAVAILABLE
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum GroupMode {
    Public,
    Tournament,
    Score,
}
struct StagePool {
    event: Document,
    stages: Vec<Document>,
    accepted: Vec<String>,
    existing: Vec<String>,
    scores: HashMap<String, EventLeaderboardState>,
}
pub(super) fn stage_participants(state: &EventLeaderboardState) -> Vec<String> {
    distinct_ids(
        state
            .groups
            .iter()
            .flat_map(|g| g.members.iter().map(|m| m.member_id.as_str())),
    )
}
fn advancing_participants(state: &EventLeaderboardState) -> Vec<String> {
    distinct_ids(
        state
            .groups
            .iter()
            .flat_map(|g| g.advancing_member_ids.iter().map(String::as_str)),
    )
}

async fn stage_candidates(
    db: &Database,
    _user: &Document,
    event: Document,
    rows: &mut [Document],
    states: &StageRuntimes,
    mode: GroupMode,
) -> DbResult<StagePool> {
    let id = text(&event, "sourceId");
    let mut items = runtime_stages(&event)?;
    if !items.is_empty() {
        overlay_stage_status(states, id, &mut items);
    }
    let accepted = ordered_accepted_ids(rows, &event, &HashSet::new());
    let mut scores = HashMap::new();
    let mut existing = Vec::new();
    let mut stages: Vec<_> = items
        .into_iter()
        .filter_map(|v| match v {
            Bson::Document(d) => Some(d),
            _ => None,
        })
        .collect();
    if mode == GroupMode::Score && !stages.windows(2).any(|s| advancement_stage(&s[0], &s[1])) {
        stages.clear();
    }
    for stage in &stages {
        let sub = text(stage, "id");
        if sub.is_empty() || !scheduled_tournament_stage(stage) {
            continue;
        }
        let state = read_leaderboard(db, id, sub, BoardView::Tournament).await?;
        existing.extend(stage_participants(&state));
        scores.insert(sub.to_owned(), state);
    }
    let existing = distinct_ids(existing.iter().map(String::as_str));
    Ok(StagePool {
        event,
        stages,
        accepted,
        existing,
        scores,
    })
}
impl StagePool {
    // Advancing players belong to the previous stage independently of their current parent membership.
    fn eligible(&self, index: usize) -> Vec<String> {
        let stage = &self.stages[index];
        if stage_status(stage) != "A" {
            return vec![];
        }
        if index > 0 {
            let prev = &self.stages[index - 1];
            if stage_status(prev) != "F" {
                return vec![];
            }
            if scheduled_tournament_stage(prev) && scheduled_tournament_stage(stage) {
                return self
                    .scores
                    .get(text(prev, "id"))
                    .map(advancing_participants)
                    .unwrap_or_default();
            }
        }
        self.accepted.clone()
    }
}

async fn assignment_targets(
    db: &Database,
    event: &Document,
    stage: &Document,
    rooms: bool,
    anchors: bool,
) -> DbResult<Vec<GroupTarget>> {
    let id = text(event, "sourceId");
    let sub = text(stage, "id");
    let groups = generated_groups(db, event, stage).await?;
    let mut targets = Vec::with_capacity(groups.len());
    for g in groups {
        let lo = if g.capacity_min > 0 {
            i64::from(g.capacity_min)
        } else {
            count(stage, "tournamentGroupCapacityMin")
        };
        let hi = if g.capacity_max > 0 {
            i64::from(g.capacity_max)
        } else {
            count(stage, "tournamentGroupCapacityMax")
        };
        if g.id.is_empty() || lo <= 0 || hi <= 0 {
            return Ok(vec![]);
        }
        let owner_id = if rooms {
            room_owner(id, sub, &g.id)
        } else {
            group_owner(id, sub, &g.id)
        };
        targets.push(GroupTarget {
            group_id: g.id,
            owner_id,
            range: GroupRange {
                min: lo.min(hi) as usize,
                max: lo.max(hi) as usize,
            },
            locked: vec![],
            ordinal: targets.len() + 1,
        });
    }
    if anchors {
        let ids = targets.iter().map(|t| t.owner_id.clone()).collect();
        let mut rows = load_owner_rosters(db, if rooms { "event" } else { "group" }, ids).await?;
        for t in &mut targets {
            if let Some(roster) = rows.get_mut(&t.owner_id) {
                t.locked = ordered_accepted_ids(roster, &Document::new(), &HashSet::new());
            }
        }
    }
    Ok(targets)
}

#[derive(Default)]
struct StageBatch {
    pools: Vec<StagePool>,
    planners: HashMap<String, StableGroupPlanner>,
    kinds: HashMap<String, String>,
    disabled: HashSet<String>,
    unweighted: StableGroupPlanner,
    empty: HashMap<String, String>,
}
impl StageBatch {
    fn planner(&self, p: &StagePool) -> (&StableGroupPlanner, &HashMap<String, String>) {
        if self.disabled.contains(text(&p.event, "workspaceGroupId")) {
            return (&self.unweighted, &self.empty);
        }
        let key = text(&p.event, "campaignId");
        (
            self.planners.get(key).unwrap_or(&self.unweighted),
            if key.is_empty() {
                &self.kinds
            } else {
                &self.empty
            },
        )
    }
}
async fn load_stages(
    db: &Database,
    user: &Document,
    filter: Document,
    mode: GroupMode,
) -> DbResult<StageBatch> {
    let public_only = mode == GroupMode::Public;
    let mut batch = StageBatch::default();
    let events = scheduler_events(db, filter, true).await?;
    if events.is_empty() {
        return Ok(batch);
    }
    let spaces = distinct_ids(events.iter().map(|e| text(e, "workspaceGroupId")));
    let directory = workspaces(db, Some(&spaces)).await?;
    let ids = distinct_ids(
        events
            .iter()
            .filter(|e| stored_status(e) == "A")
            .map(|e| text(e, "sourceId")),
    );
    let states = load_stage_runtimes(db, &ids).await?;
    let mut rosters = load_owner_rosters(db, "event", ids).await?;
    let mut required = Vec::new();
    let mut campaigns = HashSet::new();
    let mut public = HashSet::new();
    let mut global = false;
    for event in events {
        let space = text(&event, "workspaceGroupId").to_owned();
        let base = directory.get(&space).and_then(|s| s.base_id.as_deref());
        if stored_status(&event) != "A" || public_only && base.is_some() {
            continue;
        }
        let mut rows = rosters.remove(text(&event, "sourceId")).unwrap_or_default();
        let pool = stage_candidates(db, user, event, &mut rows, &states, mode).await?;
        if pool.stages.is_empty()
            || mode != GroupMode::Score && pool.accepted.len() < 2 && pool.existing.is_empty()
        {
            continue;
        }
        if space != BASE_IDS[1] && base == Some(BASE_IDS[1]) {
            batch.disabled.insert(space);
        } else {
            let campaign = text(&pool.event, "campaignId");
            if campaign.is_empty() {
                global = true;
            } else {
                campaigns.insert(campaign.to_owned());
            }
        }
        public.extend(pool.existing.iter().cloned());
        required.extend(pool.accepted.iter().chain(&pool.existing).cloned());
        batch.pools.push(pool);
    }
    let mut required = distinct_ids(required.iter().map(String::as_str));
    if required.is_empty() {
        return Ok(batch);
    }
    if global || public_only {
        let mut profiles = db
            .collection::<Document>("users")
            .find(doc! {"userId":{"$in":required.clone()}})
            .projection(doc! {"userId":1,"gender":1,"profileStatus":1})
            .await?;
        while let Some(u) = profiles.try_next().await? {
            let uid = text(&u, "userId");
            batch
                .kinds
                .insert(uid.to_owned(), text(&u, "gender").to_owned());
            if text(&u, "profileStatus").eq_ignore_ascii_case("public") {
                public.insert(uid.to_owned());
            }
        }
    }
    if public_only {
        required.retain(|id| public.contains(id));
        for p in &mut batch.pools {
            p.accepted.retain(|id| public.contains(id));
        }
        if required.is_empty() {
            batch.pools.clear();
            return Ok(batch);
        }
    }
    if !batch.disabled.is_empty() {
        batch.unweighted = StableGroupPlanner::new(GraphSnapshot {
            users: required.clone(),
            edges: vec![],
        });
    }
    if global {
        batch.planners.insert(
            String::new(),
            StableGroupPlanner::new(relevant_graph(db, &required).await?),
        );
    }
    if !campaigns.is_empty() {
        let campaigns: Vec<_> = campaigns.into_iter().collect();
        let mut graphs = campaign_graphs(db, &campaigns).await?;
        for key in campaigns {
            let mut graph = graphs.remove(&key).unwrap_or_default();
            graph.users.clone_from(&required);
            batch.planners.insert(key, StableGroupPlanner::new(graph));
        }
    }
    Ok(batch)
}

impl RoomAssignment {
    fn notification(&self, parent: &Document, scope: &str) -> NotificationIntent {
        let id = text(&self.room, "sourceId");
        let title = text(&self.room, "title");
        let kind = text(&self.room, "eventType");
        let parent_title = first_non_blank([text(parent, "title")]).unwrap_or("your event");
        let label = if kind == "tournament-room" {
            "tournament group"
        } else {
            "system-generated room"
        };
        let mut ids = self.members.clone();
        ids.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
        let fingerprint = user_fingerprint(&ids);
        NotificationIntent {
            r#type: "event-random-groups".into(),
            entity_type: "event".into(),
            entity_id: id.into(),
            recipient_scope: "random-room-participants".into(),
            recipient_user_ids: ids,
            title: format!("{title} is ready"),
            body: format!("Your {label} for {parent_title} is ready."),
            click_url: "/game".into(),
            icon_url: text(&self.room, "imageUrl").into(),
            tag: format!("event-random-room-{id}"),
            payload: [
                ("eventId", id),
                ("eventTitle", title),
                ("eventScope", kind),
                ("parentEventId", text(parent, "sourceId")),
                ("parentEventTitle", parent_title),
                ("assignmentScope", scope),
                ("assignmentFingerprint", &fingerprint),
                ("senderName", ROOM_SENDER),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect(),
            created_user: "scheduler".into(),
            ..Default::default()
        }
    }
}

// The start message must precede the room notices, but follow chat creation.
pub async fn generate_random_plans(
    chat: &Chats<'_>,
    filter: Document,
    tournament: bool,
) -> Result<Vec<NotificationIntent>, StatusCode> {
    generate_plans(chat, filter, tournament, None).await
}

#[derive(Default)]
pub(super) struct GroupTotals {
    pub plans: usize,
    pub users: HashSet<String>,
}

pub(super) async fn generate_plans(
    chat: &Chats<'_>,
    filter: Document,
    tournament: bool,
    mut totals: Option<&mut GroupTotals>,
) -> Result<Vec<NotificationIntent>, StatusCode> {
    let db = chat.db;
    let batch = load_stages(
        db,
        chat.profile,
        filter,
        if tournament {
            GroupMode::Tournament
        } else {
            GroupMode::Public
        },
    )
    .await
    .map_err(storage)?;
    let mut notices = Vec::new();
    for p in &batch.pools {
        if p.accepted.len() < 2 && p.existing.is_empty() {
            continue;
        }
        let (planner, kinds) = batch.planner(p);
        for (index, stage) in p.stages.iter().enumerate() {
            let sub = text(stage, "id");
            let users = p.eligible(index);
            if sub.is_empty() || users.is_empty() {
                continue;
            }
            let targets = assignment_targets(db, &p.event, stage, true, true)
                .await
                .map_err(storage)?;
            let plans = generate_targets(planner, &users, targets, kinds, tournament)
                .ok_or(StatusCode::INTERNAL_SERVER_ERROR)?;
            let scope = format!("random:{}:{sub}", text(&p.event, "sourceId"));
            for plan in plans {
                let a = materialize_room(db, &p.event, &plan, tournament).await?;
                let (body, kind) = a.welcome(&p.event);
                sync_main_event_chat(chat, &a.room, &a.members).await?;
                ensure_initial_system_message(chat, &plan.target.owner_id, &body, kind).await?;
                record_plan_marker(
                    db,
                    "random",
                    "random-room-members",
                    &plan.target.owner_id,
                    &scope,
                    &a.members,
                )
                .await
                .map_err(storage)?;
                if let Some(totals) = totals.as_deref_mut() {
                    totals.plans += 1;
                    totals.users.extend(
                        a.members
                            .iter()
                            .map(|u| u.trim())
                            .filter(|u| !u.is_empty())
                            .map(str::to_owned),
                    );
                }
                if a.changed && !a.members.is_empty() {
                    notices.push(a.notification(&p.event, &scope));
                }
            }
        }
    }
    Ok(notices)
}

fn advancement_stage(current: &Document, next: &Document) -> bool {
    if text(current, "id").is_empty()
        || text(next, "id").is_empty()
        || !scheduled_tournament_stage(current)
        || !scheduled_tournament_stage(next)
        || stage_status(current) != "F"
    {
        return false;
    }
    stage_status(next) == "RS"
        || stage_status(next) == "A"
            && text(next, "stageStatusUpdatedAt").is_empty()
            && text(next, "stageFinalizedAt").is_empty()
}
impl StagePool {
    fn outcome_notice(
        &self,
        stage: &Document,
        next: &Document,
        ids: Vec<String>,
        advanced: bool,
    ) -> NotificationIntent {
        let owner = text(&self.event, "sourceId");
        let sub = text(stage, "id");
        let from = first_non_blank([text(stage, "name")]).unwrap_or("Tournament stage");
        let to = first_non_blank([text(next, "name")]).unwrap_or("the next stage");
        let (key, tone, scope, position, title, body) = if advanced {
            (
                "advanced",
                "success",
                "event-stage-advancers",
                text(next, "id"),
                format!("Advanced to {to}"),
                format!("You advanced from {from} to {to}."),
            )
        } else {
            (
                "not-advanced",
                "warning",
                "event-stage-non-advancers",
                sub,
                format!("Did not advance from {from}"),
                format!("You did not advance from {from} to {to}."),
            )
        };
        let mut index = 0;
        let mut total = 0;
        for s in &self.stages {
            if !scheduled_tournament_stage(s) {
                continue;
            }
            total += 1;
            if index == 0 && text(s, "id") == position {
                index = total
            }
        }
        let kind = format!("event-stage-{key}");
        let mut tag = format!("{kind}-{owner}-{sub}");
        let mut payload: BTreeMap<String, String> = [
            ("eventId", owner),
            (
                "eventTitle",
                first_non_blank([text(&self.event, "title")]).unwrap_or("your tournament"),
            ),
            ("eventScope", "tournament-advancement"),
            ("stageTitle", from),
            ("nextStageTitle", to),
            ("senderName", ROOM_SENDER),
            ("notification_avatar_tone", "stage"),
            ("notification_avatar_icon", "emoji_events"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
        payload.insert("stageIndex".into(), index.max(1).to_string());
        payload.insert("stageTotal".into(), total.max(1).to_string());
        let revision = count(stage, "stageResultRevision");
        if revision > 1 {
            payload.insert("stageResultRevision".into(), revision.to_string());
            tag.push_str(&format!("-r{revision}"));
        }
        NotificationIntent {
            r#type: kind,
            entity_type: "event".into(),
            entity_id: owner.into(),
            recipient_scope: scope.into(),
            recipient_user_ids: ids,
            title,
            body,
            click_url: "/game".into(),
            icon_url: TOURNAMENT_IMAGE.into(),
            tag,
            payload: stage_labels(&payload, &format!("stage.{key}"), tone),
            created_user: "scheduler".into(),
            ..Default::default()
        }
    }
    async fn notify_outcomes(
        &self,
        outbox: &Outbox<'_>,
        stage: &Document,
        next: &Document,
        advancing: &[String],
    ) -> DbResult<usize> {
        let id = text(&self.event, "sourceId");
        let sub = text(stage, "id");
        let revision = count(stage, "stageResultRevision");
        let Some(state) = self.scores.get(sub) else {
            return Ok(0);
        };
        let mut audience = stage_participants(state);
        if revision <= 0 || audience.is_empty() {
            return Ok(0);
        }
        let scope = format!("{sub}:result-revision:{revision}");
        let key = plan_marker_key("score", "score-outcome", id, &scope);
        let mut sorted = audience.clone();
        sorted.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
        if outbox
            .db
            .collection::<Document>("schedulerPlanMarkers")
            .find_one(doc! {"syncKey":key,"fingerprint":user_fingerprint(&sorted)})
            .await?
            .is_some()
        {
            return Ok(0);
        }
        if !advancing.is_empty() {
            outbox
                .enqueue(&self.outcome_notice(stage, next, advancing.to_vec(), true))
                .await
                .map_err(|e| Error::custom(e.to_string()))?;
        }
        let mut others: HashSet<_> = self.accepted.iter().chain(&self.existing).collect();
        for uid in advancing {
            others.remove(uid);
        }
        audience.retain(|id| others.contains(id));
        if !audience.is_empty() {
            outbox
                .enqueue(&self.outcome_notice(stage, next, audience, false))
                .await
                .map_err(|e| Error::custom(e.to_string()))?;
        }
        record_plan_marker(outbox.db, "score", "score-outcome", id, &scope, &sorted).await?;
        Ok(1)
    }
}

async fn reconcile_score_groups(
    db: &Database,
    event: &Document,
    scope: &str,
    plans: &[GroupPlan],
) -> DbResult<usize> {
    let ids = plans
        .iter()
        .map(|plan| plan.target.owner_id.clone())
        .collect();
    let mut rows = owner_roster_fields(db, "group", ids, Document::new()).await?;
    let now = iso(OffsetDateTime::now_utc());
    let mut changed = 0;
    for plan in plans {
        let owner = &plan.target.owner_id;
        let current = rows.remove(owner).unwrap_or_default();
        if !exact_membership(&current, &plan.members).0 {
            sync_accepted_owner_members(
                db,
                "group",
                owner,
                text(event, "creatorUserId"),
                &plan.members,
                &current,
                &now,
            )
            .await
            .map_err(Error::custom)?;
            changed += 1;
        }
        record_plan_marker(
            db,
            "score",
            "group-members",
            &plan.target.group_id,
            scope,
            &plan.members,
        )
        .await?;
    }
    Ok(changed)
}

pub(super) async fn sync_advancing(outbox: &Outbox<'_>, scope: &Document) -> DbResult<usize> {
    let filter = doc! {"workspaceGroupId":scope,"$or":[{"subEvents.1":{"$exists":true}},{"subEventDefinitions.1":{"$exists":true}}]};
    let db = outbox.db;
    let batch = load_stages(db, &Document::new(), filter, GroupMode::Score).await?;
    let mut total = 0;
    for p in &batch.pools {
        let id = text(&p.event, "sourceId");
        let (planner, kinds) = batch.planner(p);
        for pair in p.stages.windows(2) {
            let (stage, next) = (&pair[0], &pair[1]);
            if !advancement_stage(stage, next) {
                continue;
            }
            let sub = text(stage, "id");
            let to = text(next, "id");
            let advancing = p
                .scores
                .get(sub)
                .map(advancing_participants)
                .unwrap_or_default();
            let targets = assignment_targets(db, &p.event, next, false, false).await?;
            if targets.is_empty() && !advancing.is_empty() {
                continue;
            }
            let plans = generate_targets(planner, &advancing, targets, kinds, true)
                .ok_or_else(|| Error::custom("incomplete tournament group assignment"))?;
            let changed =
                reconcile_score_groups(db, &p.event, &format!("score:{id}:{sub}->{to}"), &plans)
                    .await?;
            if changed > 0 {
                sync_tournament_parent(db, id, to).await?;
            }
            let published = p.notify_outcomes(outbox, stage, next, &advancing).await?;
            total += changed + published;
        }
    }
    Ok(total)
}
