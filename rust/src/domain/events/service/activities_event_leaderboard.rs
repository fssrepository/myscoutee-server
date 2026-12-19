use super::{
    activities_members::{member_id, status, text},
    event_ownership::stored_status,
    event_stage_action::stage_group_count,
};
use crate::domain::events::{
    document::activity_event::{has_leaderboard, is_tournament_stage},
    dto::event_leaderboard_dtos::*,
};
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
    error::Result as DbResult,
};
use myscoutee_base::common::distinct_ids;
use myscoutee_base::{
    common::mongo_id,
    domain::accounts::{count, profile_strings},
};
use std::collections::{BTreeMap, HashMap, HashSet};

fn leaderboard_mode(value: &str) -> &'static str {
    if value.trim().eq_ignore_ascii_case("Fifa") {
        "Fifa"
    } else {
        "Score"
    }
}

async fn tournament_event(db: &Database, id: &str) -> DbResult<Document> {
    if id.is_empty() {
        return Ok(Document::new());
    }
    let coll = db.collection::<Document>("events");
    let mut rows = coll.find(doc! {"sourceId":id}).await?;
    let mut event = Document::new();
    while let Some(row) = rows.try_next().await? {
        if event.is_empty()
            || stored_status(&row) == "A" && stored_status(&event) != "A"
            || count(&row, "acceptedMembers") >= count(&event, "acceptedMembers")
        {
            event = row;
        }
    }
    if event.is_empty() {
        event = coll
            .find_one(doc! {"_id":mongo_id::value(id)})
            .await?
            .unwrap_or_default();
    }
    if !event.is_empty() {
        // Unlike the calendar, the leaderboard uses definitions without occurrence times.
        if text(&event, "mode").eq_ignore_ascii_case("Mingle") {
            let cfg = event
                .get_document("mingleConfiguration")
                .cloned()
                .unwrap_or_default();
            let size = count(&cfg, "groupSize").max(2) as i32;
            let stages:Vec<Document>=(1..=count(&cfg,"plannedRounds").max(1)).map(|n|doc!{"id":format!("mingle-round-{n}"),"name":format!("Round {n}"),"description":"Table assignment round","location":text(&event,"location"),"tournamentGroupCapacityMin":size,"tournamentGroupCapacityMax":size,"capacityMin":size,"capacityMax":count(&event,"capacityMax") as i32}).collect();
            event.insert("subEvents", stages);
        } else if !event.get_array("subEvents").is_ok_and(|v| !v.is_empty()) {
            let mut stages = Vec::new();
            for (i, v) in event
                .get_array("subEventDefinitions")
                .into_iter()
                .flatten()
                .enumerate()
            {
                let Some(mut row) = v.as_document().cloned() else {
                    continue;
                };
                if text(&row, "id").is_empty() {
                    row.insert("id", format!("subevent-{}", i + 1));
                }
                if text(&row, "name").is_empty() {
                    row.insert("name", format!("Sub Event {}", i + 1));
                }
                stages.push(row);
            }
            event.insert("subEvents", stages);
        }
    }
    Ok(event)
}

pub(super) fn tournament_stage<'a>(event: &'a Document, id: &str) -> Option<&'a Document> {
    event
        .get_array("subEvents")
        .into_iter()
        .flatten()
        .filter_map(Bson::as_document)
        .find(|s| !id.is_empty() && text(s, "id") == id)
}
fn can_manage_groups(event: &Document, actor: &str) -> bool {
    !actor.is_empty()
        && (text(event, "ownerUserId") == actor
            || text(event, "creatorUserId") == actor
            || profile_strings(event, "admins").iter().any(|a| a == actor))
}
type Group = EventTournamentGroup;
#[derive(Default)]
struct StageGroups {
    groups: Vec<Group>,
    runtime: Document,
    manual: Vec<Document>,
}
pub(super) async fn generated_groups(
    db: &Database,
    event: &Document,
    stage: &Document,
) -> DbResult<Vec<Group>> {
    let id = text(stage, "id");
    if text(event, "mode").eq_ignore_ascii_case("Mingle") {
        let source = text(event, "sourceId");
        let n = id
            .strip_prefix("mingle-round-")
            .and_then(|v| v.parse::<i32>().ok())
            .unwrap_or_default();
        if n <= 0 {
            return Ok(vec![]);
        }
        let Some(round) = db
            .collection::<Document>("activityMingleRounds")
            .find_one(doc! {"eventId":source,"roundNumber":n})
            .await?
        else {
            return Ok(vec![]);
        };
        let mut tables: Vec<_> = round
            .get_array("tables")
            .into_iter()
            .flatten()
            .filter_map(Bson::as_document)
            .collect();
        tables.sort_by_key(|t| count(t, "tableNumber"));
        return Ok(tables
            .into_iter()
            .map(|t| {
                let num = count(t, "tableNumber").max(1);
                let size = t.get_array("memberUserIds").map_or(0, |v| v.len() as i32);
                Group {
                    id: format!("{source}:{id}:table:{num}"),
                    name: format!("Table {num}"),
                    source: "generated".into(),
                    capacity_min: size,
                    capacity_max: size,
                    ..Default::default()
                }
            })
            .collect());
    }
    Ok((0..stage_group_count(event, stage)?)
        .map(|i| {
            let suffix = char::from_u32(('A' as u16).wrapping_add(i as u16) as u32)
                .unwrap_or(char::REPLACEMENT_CHARACTER);
            Group {
                id: format!("{id}:group:{}", i + 1),
                name: format!("Group {suffix}"),
                source: "generated".into(),
                capacity_min: count(stage, "tournamentGroupCapacityMin") as i32,
                capacity_max: count(stage, "tournamentGroupCapacityMax") as i32,
                ..Default::default()
            }
        })
        .collect())
}
async fn resolve_groups(
    db: &Database,
    owner: &str,
    sub: &str,
    event: &Document,
    stage: Option<&Document>,
) -> DbResult<StageGroups> {
    let mut result = StageGroups::default();
    let mut index = HashMap::new();
    let mut put = |g: Group| {
        let i = *index.entry(g.id.clone()).or_insert(result.groups.len());
        if i == result.groups.len() {
            result.groups.push(g)
        } else {
            result.groups[i] = g;
        }
    };
    if let Some(stage) = stage {
        for g in generated_groups(db, event, stage).await? {
            put(g);
        }
    }
    if let Some(runtime) = db
        .collection::<Document>("activitySubEventStageRuntime")
        .find_one(doc! {"ownerId":owner,"subEventId":sub})
        .await?
    {
        let mut manual: Vec<Document> = db
            .collection::<Document>("activitySubEventGroups")
            .find(doc! {"ownerId":member_id(&runtime),"status":{"$ne":"D"}})
            .await?
            .try_collect()
            .await?;
        manual.retain(|d| !text(d, "groupId").is_empty());
        manual.sort_by(|a, b| {
            text(a, "createdDate")
                .cmp(text(b, "createdDate"))
                .then_with(|| {
                    text(a, "groupId")
                        .encode_utf16()
                        .cmp(text(b, "groupId").encode_utf16())
                })
        });
        for row in &manual {
            let lower = count(row, "capacityMin") as i32;
            put(Group {
                id: text(row, "groupId").into(),
                name: text(row, "name").into(),
                source: "manual".into(),
                capacity_min: lower,
                capacity_max: lower.max(count(row, "capacityMax") as i32),
                ..Default::default()
            });
        }
        result.runtime = runtime;
        result.manual = manual;
    }
    Ok(result)
}
pub(super) fn group_owner(owner: &str, sub: &str, id: &str) -> String {
    if owner.is_empty() || sub.is_empty() || id == owner || id.starts_with(&format!("{owner}:")) {
        id.to_owned()
    } else {
        format!("{owner}:{sub}:{id}")
    }
}
pub(super) fn room_owner(owner: &str, sub: &str, id: &str) -> String {
    format!("random-room:{owner}:{sub}:{id}")
}
type Rosters = HashMap<String, Vec<Document>>;
struct GroupRosters {
    rooms: Rosters,
    groups: Rosters,
}
pub(super) async fn load_owner_rosters(
    db: &Database,
    kind: &str,
    ids: Vec<String>,
) -> DbResult<Rosters> {
    owner_roster_fields(
        db,
        kind,
        ids,
        doc! {"ownerId":1,"userId":1,"status":1,"organizerOnly":1,"role":1,"actionAtIso":1},
    )
    .await
}
pub(super) async fn owner_roster_fields(
    db: &Database,
    kind: &str,
    ids: Vec<String>,
    fields: Document,
) -> DbResult<Rosters> {
    let mut result = Rosters::new();
    if !ids.is_empty() {
        let mut rows = db
            .collection::<Document>("activityMembers")
            .find(doc! {"ownerType":kind,"ownerId":{"$in":ids}})
            .projection(fields)
            .await?;
        while let Some(row) = rows.try_next().await? {
            result
                .entry(text(&row, "ownerId").into())
                .or_default()
                .push(row);
        }
    }
    Ok(result)
}
async fn load_group_rosters(
    db: &Database,
    owner: &str,
    sub: &str,
    groups: &[Group],
    include_legacy: bool,
) -> DbResult<GroupRosters> {
    let mut ids = Vec::new();
    let mut rooms = Vec::new();
    for g in groups {
        rooms.push(room_owner(owner, sub, &g.id));
        ids.push(group_owner(owner, sub, &g.id));
        if include_legacy {
            ids.push(g.id.clone());
        }
    }
    Ok(GroupRosters {
        rooms: load_owner_rosters(db, "event", rooms).await?,
        groups: load_owner_rosters(db, "group", ids).await?,
    })
}
fn group_membership(
    g: &mut Group,
    kind: &str,
    id: String,
    viewer: &str,
    rows: Option<&Vec<Document>>,
) -> bool {
    let (mut accepted, mut pending, mut invited) = (HashSet::new(), HashSet::new(), false);
    for m in rows.into_iter().flatten() {
        let uid = text(m, "userId");
        if uid.is_empty() {
            continue;
        }
        match status(m) {
            "accepted" if m.get_bool("organizerOnly") != Ok(true) => {
                accepted.insert(uid);
            }
            "pending" => {
                pending.insert(uid);
            }
            "I" => invited = true,
            _ => {}
        }
    }
    g.member_owner_type = kind.into();
    g.member_owner_id = id;
    g.members_accepted = accepted.len() as i32;
    g.members_pending = pending.len() as i32;
    g.viewer_accepted = accepted.contains(viewer);
    !accepted.is_empty() || !pending.is_empty() || invited
}
fn group_metrics(runtime: &Document, id: &str) -> BTreeMap<String, EventTournamentResourceMetric> {
    let mut totals = BTreeMap::<String, EventTournamentResourceMetric>::new();
    if let Ok(owners) = runtime
        .get_document("groupResourceMetricsByAssetOwnerId")
        .and_then(|m| m.get_document(id))
    {
        for metrics in owners.values().filter_map(Bson::as_document) {
            for (key, v) in metrics {
                if let Some(row) = v.as_document() {
                    let m = totals.entry(key.clone()).or_default();
                    m.accepted += count(row, "accepted") as i32;
                    m.pending += count(row, "pending") as i32;
                    m.capacity_min += count(row, "capacityMin") as i32;
                    m.capacity_max += count(row, "capacityMax") as i32;
                }
            }
        }
    }
    for m in totals.values_mut() {
        m.capacity_max = m.capacity_max.max(m.capacity_min);
    }
    totals
}
async fn tournament_groups(
    db: &Database,
    owner: &str,
    event: &Document,
    stage: &Document,
    viewer: &str,
) -> DbResult<Vec<Group>> {
    let sub = text(stage, "id");
    let mut resolved = resolve_groups(db, owner, sub, event, Some(stage)).await?;
    let rosters = load_group_rosters(db, owner, sub, &resolved.groups, false).await?;
    for g in &mut resolved.groups {
        g.capacity_max = g.capacity_max.max(g.capacity_min);
        let room = room_owner(owner, sub, &g.id);
        if !group_membership(g, "event", room.clone(), viewer, rosters.rooms.get(&room)) {
            let id = group_owner(owner, sub, &g.id);
            group_membership(g, "group", id.clone(), viewer, rosters.groups.get(&id));
        }
        g.resource_metrics_by_type = group_metrics(&resolved.runtime, &g.id);
    }
    Ok(resolved.groups)
}
async fn tournament_state(
    db: &Database,
    owner: &str,
    event: &Document,
    actor: &str,
    viewer: &str,
) -> DbResult<EventTournamentGroupsState> {
    let mut result = EventTournamentGroupsState {
        event_id: owner.into(),
        title: text(event, "title").into(),
        subtitle: text(event, "subtitle").into(),
        can_manage: can_manage_groups(event, actor),
        stages: vec![],
    };
    for (i, v) in event
        .get_array("subEvents")
        .into_iter()
        .flatten()
        .enumerate()
    {
        let Some(s) = v.as_document() else { continue };
        if !is_tournament_stage(s) || count(s, "capacityMax") == 0 && !has_leaderboard(s) {
            continue;
        }
        result.stages.push(EventTournamentStage {
            sub_event_id: text(s, "id").into(),
            title: text(s, "name").into(),
            description: text(s, "description").into(),
            location: text(s, "location").into(),
            start_at: text(s, "startAt").into(),
            end_at: text(s, "endAt").into(),
            stage_number: (i + 1) as i32,
            stage_status: text(s, "stageStatus").into(),
            leaderboard_type: leaderboard_mode(text(s, "tournamentLeaderboardType")).into(),
            advance_per_group: count(s, "tournamentAdvancePerGroup") as i32,
            groups: tournament_groups(db, owner, event, s, viewer).await?,
        });
    }
    Ok(result)
}
pub async fn query_tournament_groups(
    db: &Database,
    id: &str,
    actor: &str,
    viewer: &str,
) -> DbResult<EventTournamentGroupsState> {
    tournament_state(db, id, &tournament_event(db, id).await?, actor, viewer).await
}
pub async fn query_stage_groups(
    db: &Database,
    id: &str,
    slot: &str,
    sub: &str,
    viewer: &str,
) -> DbResult<Vec<Group>> {
    let owner = if slot.is_empty() { id } else { slot };
    if owner.is_empty() || sub.is_empty() {
        return Ok(vec![]);
    }
    let mut event = tournament_event(db, owner).await?;
    if tournament_stage(&event, sub).is_none() && !slot.is_empty() {
        event = tournament_event(db, id).await?;
    }
    if let Some(stage) = tournament_stage(&event, sub) {
        tournament_groups(db, owner, &event, stage, viewer).await
    } else {
        Ok(vec![])
    }
}

use super::{activities_resources::stage_metadata, event_stage_action::save_stage_record};
use crate::domain::affinity::service::affinity_recompute_task::event_changed;
use axum::http::StatusCode;
use myscoutee_base::common::iso;
use time::OffsetDateTime;
const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;

fn manual_group_id(runtime: &str, rows: &[Document]) -> String {
    let used: HashSet<_> = rows.iter().map(|d| text(d, "groupId")).collect();
    let mut i = rows.len() + 1;
    loop {
        let id = format!("{runtime}:manual-group:{i}");
        if !used.contains(id.as_str()) {
            return id;
        }
        i += 1;
    }
}
fn matches_group_owner(id: &str, owner: &str, parent: &Document, event: &Document) -> bool {
    if id.is_empty() || owner == id {
        return true;
    }
    if event.is_empty() {
        return owner.starts_with(&format!("{id}:slot:"));
    }
    text(event, "parentEventId") == id
        && parent.get("workspaceGroupId") == event.get("workspaceGroupId")
}

impl StageGroups {
    async fn save_count(
        &self,
        db: &Database,
        owner: &str,
        sub: &str,
        actor: &str,
    ) -> Result<String, StatusCode> {
        let now = iso(OffsetDateTime::now_utc());
        let mut patch = doc! {"ownerId":owner,"subEventId":sub,"groupsCount":self.groups.len() as i32,"updatedUser":actor,"updatedDate":&now};
        stage_metadata(&mut patch, &self.runtime, owner, sub, actor, &now);
        save_stage_record(
            &db.collection("activitySubEventStageRuntime"),
            &self.runtime,
            patch,
        )
        .await
    }
}

fn request_text(s: &Option<String>) -> &str {
    s.as_deref().unwrap_or_default().trim()
}

pub async fn change_tournament_group(
    db: &Database,
    actor: &str,
    req: &EventTournamentGroupUpsertRequest,
    remove: bool,
) -> Result<EventTournamentGroupsState, StatusCode> {
    let (id, slot, sub) = (
        request_text(&req.event_id),
        request_text(&req.slot_id),
        request_text(&req.sub_event_id),
    );
    let owner = if slot.is_empty() { id } else { slot };
    let (gid, name) = (request_text(&req.group_id), request_text(&req.name));
    if owner.is_empty()
        || sub.is_empty()
        || actor.is_empty()
        || remove && gid.is_empty()
        || !remove && name.is_empty()
    {
        return query_tournament_groups(db, owner, actor, actor)
            .await
            .map_err(|_| STORAGE);
    }
    let owner_event = tournament_event(db, owner).await.map_err(|_| STORAGE)?;
    let requested = if !id.is_empty() && owner != id {
        tournament_event(db, id).await.map_err(|_| STORAGE)?
    } else {
        Document::new()
    };
    let parent = if requested.is_empty() {
        &owner_event
    } else {
        &requested
    };
    if !can_manage_groups(parent, actor) || !matches_group_owner(id, owner, parent, &owner_event) {
        return Err(StatusCode::FORBIDDEN);
    }
    let event = if owner_event.is_empty() {
        parent
    } else {
        &owner_event
    };
    let stage = tournament_stage(event, sub);
    let resolved = resolve_groups(db, owner, sub, event, stage)
        .await
        .map_err(|_| STORAGE)?;
    let runtime = resolved.save_count(db, owner, sub, actor).await?;
    let create = !remove && gid.is_empty();
    let gid = if create {
        manual_group_id(&runtime, &resolved.manual)
    } else {
        gid.to_owned()
    };
    let coll = db.collection::<Document>("activitySubEventGroups");
    let key = doc! {"ownerId":&runtime,"groupId":&gid};
    let now = iso(OffsetDateTime::now_utc());
    let mut patch = doc! {"updatedDate":&now,"updatedUser":actor};
    let changed = if remove {
        patch.insert("status", "D");
        coll.update_one(key, doc! {"$set":patch})
            .await
            .map_err(|_| STORAGE)?
            .matched_count
            > 0
    } else {
        let prev = coll
            .find_one(key.clone())
            .await
            .map_err(|_| STORAGE)?
            .unwrap_or_default();
        if create && !prev.is_empty() && text(&prev, "status") != "D" {
            return Err(StatusCode::CONFLICT);
        }
        let lower = req.capacity_min.unwrap_or_default().max(0);
        patch.extend(key);
        patch.insert("name", name);
        patch.insert("capacityMin", lower);
        patch.insert(
            "capacityMax",
            req.capacity_max.unwrap_or_default().max(lower),
        );
        stage_metadata(&mut patch, &prev, &runtime, &gid, actor, &now);
        save_stage_record(&coll, &prev, patch).await?;
        true
    };
    resolve_groups(db, owner, sub, event, stage)
        .await
        .map_err(|_| STORAGE)?
        .save_count(db, owner, sub, actor)
        .await?;
    if changed {
        event_changed(db, owner, actor).await.map_err(|_| STORAGE)?;
    }
    tournament_state(db, owner, event, actor, actor)
        .await
        .map_err(|_| STORAGE)
}

use super::{activities_members::member_access, activities_resources::authorization_event_id};
use crate::domain::events::algorithm::r#gen::event_generator_by_score::{generate, placeholder};
use myscoutee_base::common::{initials, parse_exact_instant};
type Player = EventLeaderboardMember;
type Ranking = EventLeaderboardGroup;
type Score = EventLeaderboardScoreStandingRow;
type Fifa = EventLeaderboardFifaStandingRow;
struct PlayerState {
    name: String,
    state: &'static str,
}
type Players = HashMap<String, PlayerState>;

fn player_status(states: &Players, id: &str, group: &str) -> &'static str {
    if !group.is_empty()
        && id
            .strip_prefix(group)
            .is_some_and(|s| s.starts_with("-member-"))
    {
        return "V";
    }
    states.get(id).map_or("A", |p| p.state)
}
#[derive(Clone, Copy)]
pub(super) enum BoardView<'a> {
    Viewer(&'a Document),
    Tournament,
    Audience,
}

pub(super) async fn stage_event_members(db: &Database, owner: &str) -> DbResult<Vec<String>> {
    let events = load_owner_rosters(db, "event", vec![owner.to_owned()]).await?;
    Ok(distinct_ids(
        events
            .get(owner)
            .into_iter()
            .flatten()
            .filter(|row| status(row) == "accepted")
            .map(|row| text(row, "userId")),
    ))
}

impl GroupRosters {
    async fn leaderboard_members(
        self,
        db: &Database,
        view: BoardView<'_>,
        owner: &str,
        sub: &str,
        groups: &[Group],
    ) -> DbResult<(Rosters, HashMap<String, Document>)> {
        let mut selected = Rosters::new();
        let mut eligible: Option<HashSet<String>> = None;
        let mut ids = HashSet::new();
        for g in groups {
            let room = room_owner(owner, sub, &g.id);
            let members = if let Some(rows) = self.rooms.get(&room) {
                if let BoardView::Viewer(user) = view {
                    if !member_access(db, user, &room, owner, sub, false).await? {
                        continue;
                    }
                }
                rows.clone()
            } else if let Some(rows) = self.groups.get(&group_owner(owner, sub, &g.id)) {
                rows.clone()
            } else if let Some(rows) = self.groups.get(&g.id) {
                if matches!(view, BoardView::Viewer(_)) {
                    rows.clone()
                } else {
                    if eligible.is_none() {
                        eligible =
                            Some(stage_event_members(db, owner).await?.into_iter().collect());
                    }
                    rows.iter()
                        .filter(|m| {
                            eligible
                                .as_ref()
                                .is_some_and(|ids| ids.contains(text(m, "userId")))
                        })
                        .cloned()
                        .collect()
                }
            } else {
                continue;
            };
            if !matches!(view, BoardView::Audience) {
                ids.extend(
                    members
                        .iter()
                        .map(|m| text(m, "userId").to_owned())
                        .filter(|s| !s.is_empty()),
                );
            }
            selected.insert(g.id.clone(), members);
        }
        let mut users = HashMap::new();
        if !ids.is_empty() {
            let mut rows = db
                .collection::<Document>("users")
                .find(doc! {"userId":{"$in":ids.into_iter().collect::<Vec<_>>()}})
                .projection(doc! {"userId":1,"name":1,"initials":1,"images":1})
                .await?;
            while let Some(u) = rows.try_next().await? {
                users.entry(text(&u, "userId").to_owned()).or_insert(u);
            }
        }
        Ok((selected, users))
    }
}

fn ranking_players(rows: &[Document], users: &HashMap<String, Document>) -> (Vec<Player>, Players) {
    let mut states = Players::new();
    let mut accepted = Vec::new();
    for m in rows {
        let id = text(m, "userId");
        if id.is_empty() {
            continue;
        }
        let state = match status(m) {
            "accepted" => {
                accepted.push(m);
                "A"
            }
            "removed" => "R",
            "disqualified" => "DQ",
            _ => "A",
        };
        let name = users
            .get(id)
            .map(|u| text(u, "name"))
            .filter(|v| !v.is_empty())
            .unwrap_or(id)
            .to_owned();
        states.insert(id.into(), PlayerState { name, state });
    }
    let manager = |m: &Document| matches!(text(m, "role"), "Admin" | "Manager");
    accepted.sort_by(|a, b| {
        manager(b)
            .cmp(&manager(a))
            .then_with(|| text(b, "actionAtIso").cmp(text(a, "actionAtIso")))
            .then_with(|| text(a, "userId").cmp(text(b, "userId")))
    });
    let mut seen = HashSet::new();
    let mut players = Vec::new();
    for m in accepted {
        let id = text(m, "userId");
        if !seen.insert(id) {
            continue;
        }
        let p = if let Some(u) = users.get(id) {
            Player {
                member_id: id.into(),
                member_name: text(u, "name").into(),
                initials: text(u, "initials").into(),
                avatar_url: profile_strings(u, "images").into_iter().next(),
            }
        } else {
            Player {
                member_id: id.into(),
                member_name: id.into(),
                initials: initials(id),
                avatar_url: None,
            }
        };
        players.push(p);
    }
    (players, states)
}
fn fill_seats(players: &[Player], group: &str, capacity: i32, entries: &[Document]) -> Vec<Player> {
    let mut output = players.to_vec();
    let mut seen: HashSet<_> = players.iter().map(|p| p.member_id.clone()).collect();
    let mut add = |out: &mut Vec<Player>, id: &str| {
        if !id.is_empty() && seen.insert(id.to_owned()) {
            out.push(Player {
                member_id: id.into(),
                member_name: if placeholder(group, id) { "-----" } else { id }.into(),
                ..Default::default()
            });
        }
    };
    for entry in entries {
        for k in ["memberId", "homeMemberId", "awayMemberId"] {
            add(&mut output, text(entry, k));
        }
    }
    let mut i = 1;
    while output.len() < (capacity.max(2) as usize) {
        add(&mut output, &format!("{group}-member-{i}"));
        i += 1;
    }
    output
}

fn signed_score(row: &Document, key: &str) -> i32 {
    match row.get(key) {
        Some(Bson::Int32(n)) => *n,
        Some(Bson::Int64(n)) => *n as i32,
        Some(Bson::Double(n)) => *n as i32,
        _ => 0,
    }
}

fn load_scores(group: &mut Ranking, entries: &[Document]) {
    for e in entries {
        let ms = parse_exact_instant(text(e, "createdAtIso"))
            .map_or(0, |t| t.unix_timestamp_nanos().div_euclid(1_000_000) as i64);
        match text(e, "entryType") {
            "score" => group.score_entries.push(EventLeaderboardScoreEntry {
                id: member_id(e),
                member_id: text(e, "memberId").into(),
                value: signed_score(e, "scoreValue"),
                note: text(e, "note").into(),
                created_at_ms: ms,
            }),
            "fifa" => group.fifa_matches.push(EventLeaderboardFifaMatch {
                id: member_id(e),
                home_member_id: text(e, "homeMemberId").into(),
                away_member_id: text(e, "awayMemberId").into(),
                home_score: signed_score(e, "homeScore"),
                away_score: signed_score(e, "awayScore"),
                note: text(e, "note").into(),
                created_at_ms: ms,
            }),
            _ => {}
        }
    }
    group
        .score_entries
        .sort_by_key(|e| std::cmp::Reverse(e.created_at_ms));
    group
        .fifa_matches
        .sort_by_key(|m| std::cmp::Reverse(m.created_at_ms));
}

// Former players keep a display row, but do not participate in qualification.
fn append_former_players(g: &mut Ranking, states: &Players) {
    let mut scores = HashMap::new();
    let mut matches = HashMap::new();
    for (i, row) in g.score_rows.iter_mut().enumerate() {
        if let Some(player) = states.get(&row.member_id) {
            row.member_name = player.name.clone();
        }
        row.participant_state = player_status(states, &row.member_id, &g.group_id).into();
        scores.insert(row.member_id.clone(), i);
    }
    for (i, row) in g.fifa_rows.iter_mut().enumerate() {
        if let Some(player) = states.get(&row.member_id) {
            row.member_name = player.name.clone();
        }
        row.participant_state = player_status(states, &row.member_id, &g.group_id).into();
        matches.insert(row.member_id.clone(), i);
    }
    let (ranked_scores, ranked_matches) = (scores.len(), matches.len());
    for e in &g.score_entries {
        let Some(player) = states.get(&e.member_id).filter(|p| p.state != "A") else {
            continue;
        };
        let i = *scores.entry(e.member_id.clone()).or_insert_with(|| {
            g.score_rows.push(Score {
                member_id: e.member_id.clone(),
                member_name: player.name.clone(),
                participant_state: player.state.into(),
                ..Default::default()
            });
            g.score_rows.len() - 1
        });
        if i >= ranked_scores {
            let r = &mut g.score_rows[i];
            r.total = r.total.wrapping_add(e.value);
            r.updates += 1;
        }
    }
    let mut record = |id: &str, goals: i32, against: i32| {
        let Some(player) = states.get(id).filter(|p| p.state != "A") else {
            return;
        };
        let i = *matches.entry(id.to_owned()).or_insert_with(|| {
            g.fifa_rows.push(Fifa {
                member_id: id.into(),
                member_name: player.name.clone(),
                participant_state: player.state.into(),
                ..Default::default()
            });
            g.fifa_rows.len() - 1
        });
        if i >= ranked_matches {
            g.fifa_rows[i].record_match(goals, against);
        }
    };
    for m in &g.fifa_matches {
        record(&m.home_member_id, m.home_score, m.away_score);
        record(&m.away_member_id, m.away_score, m.home_score);
    }
}
fn position_standings(g: &mut Ranking) {
    g.score_rows.sort_by(|a, b| {
        a.participant_state
            .cmp(&b.participant_state)
            .then_with(|| a.compare(b))
    });
    g.fifa_rows.sort_by(|a, b| {
        a.participant_state
            .cmp(&b.participant_state)
            .then_with(|| a.compare(b))
    });
    let label = |s: &str, i: usize| {
        if s == "A" {
            (i + 1).to_string()
        } else {
            s.into()
        }
    };
    for (i, r) in g.score_rows.iter_mut().enumerate() {
        r.position_label = label(&r.participant_state, i);
    }
    for (i, r) in g.fifa_rows.iter_mut().enumerate() {
        r.position_label = label(&r.participant_state, i);
    }
}

pub async fn leaderboard(
    db: &Database,
    user: &Document,
    owner: &str,
    sub: &str,
) -> DbResult<EventLeaderboardState> {
    read_leaderboard(db, owner, sub, BoardView::Viewer(user)).await
}

pub(super) async fn read_leaderboard(
    db: &Database,
    owner: &str,
    sub: &str,
    view: BoardView<'_>,
) -> DbResult<EventLeaderboardState> {
    let mut result = EventLeaderboardState {
        event_id: owner.into(),
        sub_event_id: sub.into(),
        leaderboard_type: "Score".into(),
        ..Default::default()
    };
    if owner.is_empty() || sub.is_empty() {
        return Ok(result);
    }
    let event = tournament_event(db, authorization_event_id(owner, "")).await?;
    let Some(stage) = tournament_stage(&event, sub) else {
        return Ok(result);
    };
    result.title = text(stage, "name").into();
    result.leaderboard_type = leaderboard_mode(text(stage, "tournamentLeaderboardType")).into();
    let resolved = resolve_groups(db, owner, sub, &event, Some(stage)).await?;
    if resolved.groups.is_empty() {
        return Ok(result);
    }
    let mut by_id = HashMap::<String, Vec<Document>>::new();
    if !matches!(view, BoardView::Audience) {
        let mut entries = db
            .collection::<Document>("eventLeaderboardEntries")
            .find(doc! {"eventId":owner,"subEventId":sub})
            .await?;
        while let Some(e) = entries.try_next().await? {
            by_id.entry(text(&e, "groupId").into()).or_default().push(e);
        }
    }
    let rosters = load_group_rosters(db, owner, sub, &resolved.groups, true).await?;
    let (members, users) = rosters
        .leaderboard_members(db, view, owner, sub, &resolved.groups)
        .await?;
    if matches!(view, BoardView::Tournament) && members.values().all(Vec::is_empty) {
        return Ok(result);
    }
    for group in resolved.groups {
        let id = group.id;
        let entries = by_id.remove(&id).unwrap_or_default();
        let mut g = Ranking {
            group_id: id.clone(),
            title: group.name,
            advance_per_group: count(stage, "tournamentAdvancePerGroup") as i32,
            ..Default::default()
        };
        let (accepted, states) =
            ranking_players(members.get(&id).map_or(&[], Vec::as_slice), &users);
        if matches!(view, BoardView::Audience) {
            if members.get(&id).is_some_and(|rows| !rows.is_empty()) {
                g.members = accepted;
                result.groups.push(g);
            }
            continue;
        }
        let seats = fill_seats(&accepted, &id, group.capacity_max, &[]);
        g.members = if matches!(view, BoardView::Viewer(_)) {
            fill_seats(&accepted, &id, group.capacity_max, &entries)
        } else {
            accepted
        };
        g.member_count = g.members.len() as i32;
        load_scores(&mut g, &entries);
        generate(&mut g, &seats, &result.leaderboard_type);
        g.advancing_member_ids
            .retain(|uid| player_status(&states, uid, &id) == "A");
        if matches!(view, BoardView::Tournament) {
            let accepted: HashSet<_> = g.members.iter().map(|m| m.member_id.as_str()).collect();
            g.advancing_member_ids
                .retain(|uid| accepted.contains(uid.as_str()));
        }
        append_former_players(&mut g, &states);
        position_standings(&mut g);
        result.groups.push(g);
    }
    Ok(result)
}

use crate::domain::access::security::member_policy_facts::event_member_allowed;
use uuid::Uuid;
pub async fn upsert_entry(
    db: &Database,
    user: &Document,
    req: &EventLeaderboardEntryUpsertRequest,
) -> Result<EventLeaderboardState, StatusCode> {
    let (actor, owner, sub, gid) = (
        request_text(&req.actor_user_id),
        request_text(&req.event_id),
        request_text(&req.sub_event_id),
        request_text(&req.group_id),
    );
    if actor.is_empty() || actor != text(user, "userId") || owner.is_empty() {
        return Err(StatusCode::FORBIDDEN);
    }
    // Check the occurrence policy as well as the service's definition policy.
    let parent = authorization_event_id(owner, "");
    for id in std::iter::once(owner).chain((parent != owner).then_some(parent)) {
        if !event_member_allowed(db, "event.leaderboard.entry.submit", id, user)
            .await
            .map_err(|_| STORAGE)?
        {
            return Err(StatusCode::FORBIDDEN);
        }
    }
    let read = || async { leaderboard(db, user, owner, sub).await.map_err(|_| STORAGE) };
    if sub.is_empty() || gid.is_empty() {
        return read().await;
    }
    let coll = db.collection::<Document>("eventLeaderboardEntries");
    let now = iso(OffsetDateTime::now_utc());
    let mut entry = doc! {"eventId":owner,"subEventId":sub,"groupId":gid};
    let mut current = Document::new();
    if leaderboard_mode(request_text(&req.mode)) == "Fifa" {
        let (home, away) = (
            request_text(&req.home_member_id),
            request_text(&req.away_member_id),
        );
        if home.is_empty() || away.is_empty() || home == away {
            return read().await;
        }
        let key = if home.encode_utf16().cmp(away.encode_utf16()).is_le() {
            format!("{home}:{away}")
        } else {
            format!("{away}:{home}")
        };
        entry.insert("entryType", "fifa");
        entry.insert("pairKey", key);
        current = coll
            .find_one(entry.clone())
            .await
            .map_err(|_| STORAGE)?
            .unwrap_or_default();
        entry.insert("homeMemberId", home);
        entry.insert("awayMemberId", away);
        entry.insert("homeScore", req.home_score.unwrap_or_default().max(0));
        entry.insert("awayScore", req.away_score.unwrap_or_default().max(0));
    } else {
        let id = request_text(&req.member_id);
        let Some(score) = req.score_value.filter(|_| !id.is_empty()) else {
            return read().await;
        };
        entry.insert("entryType", "score");
        entry.insert("memberId", id);
        entry.insert("scoreValue", score);
    }
    if text(&current, "syncKey").is_empty() {
        entry.insert("syncKey", Uuid::new_v4().to_string());
    }
    entry.extend(doc!{"note":request_text(&req.note),"createdAtIso":&now,"createdUser":actor,"updatedDate":&now,"updatedUser":actor});
    save_stage_record(&coll, &current, entry).await?;
    event_changed(db, owner, actor).await.map_err(|_| STORAGE)?;
    read().await
}
