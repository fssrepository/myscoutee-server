use super::member_directory::profiles;
use super::{
    activities_event_leaderboard::load_owner_rosters,
    activities_members::{ordered_accepted_ids, text},
    event_join::join_snapshot,
    event_ownership::stored_status,
    event_sync::{event_initials, normalize_mingle},
};
use crate::domain::{
    access::security::member_policy_facts::can_manage_event,
    events::{
        algorithm::r#gen::event_generator_by_mingle::MingleTable as Assignment,
        dto::mingle_dtos::{MingleParticipant, MingleState, MingleTable},
    },
};
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
};
use myscoutee_base::{
    common::{first_non_blank, parse_instant},
    domain::accounts::{count, profile_strings},
};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use time::OffsetDateTime;
pub(super) const SESSIONS: &str = "activityMingleSessions";
pub(super) const ROUNDS: &str = "activityMingleRounds";
#[derive(Serialize, Debug)]
pub struct MingleError {
    #[serde(skip)]
    pub status: StatusCode,
    pub code: &'static str,
    pub parameters: HashMap<&'static str, usize>,
}
fn failure(status: StatusCode, code: &'static str) -> MingleError {
    MingleError {
        status,
        code,
        parameters: HashMap::new(),
    }
}
fn conflict(code: &'static str) -> MingleError {
    failure(StatusCode::CONFLICT, code)
}
impl From<mongodb::error::Error> for MingleError {
    fn from(_: mongodb::error::Error) -> Self {
        failure(StatusCode::SERVICE_UNAVAILABLE, "MINGLE_ACTION_FAILED")
    }
}
impl From<StatusCode> for MingleError {
    fn from(status: StatusCode) -> Self {
        failure(status, "MINGLE_ACTION_FAILED")
    }
}
type Result<T> = std::result::Result<T, MingleError>;

pub(super) async fn mingle_event(db: &Database, id: &str) -> Result<Option<Document>> {
    if id.is_empty() {
        return Ok(None);
    }
    let rows: Vec<Document> = db
        .collection::<Document>("events")
        .find(doc! {"sourceId":id,"generated":{"$ne":true},"mode":"Mingle"})
        .await?
        .try_collect()
        .await?;
    let rank = |r: &Document| {
        (
            text(r, "ownerUserId") == text(r, "creatorUserId"),
            stored_status(r) == "A",
        )
    };
    Ok(rows.into_iter().reduce(|a, b| {
        if rank(&b) > rank(&a)
            || rank(&a) == rank(&b) && text(&b, "updatedDate") > text(&a, "updatedDate")
        {
            b
        } else {
            a
        }
    }))
}
fn sub_id(n: i32) -> String {
    if n > 0 {
        format!("mingle-round-{n}")
    } else {
        String::new()
    }
}
fn group_id(id: &str, n: i32, t: i32) -> String {
    if id.is_empty() || n < 1 || t < 1 {
        String::new()
    } else {
        format!("{id}:{}:table:{t}", sub_id(n))
    }
}
pub(super) fn stored_tables(round: &Document) -> Vec<Assignment> {
    round
        .get_array("tables")
        .into_iter()
        .flatten()
        .filter_map(Bson::as_document)
        .map(|d| Assignment {
            table_number: count(d, "tableNumber") as i32,
            member_user_ids: profile_strings(d, "memberUserIds"),
        })
        .collect()
}

// Completed rounds retain their final membership even if a later round moves a participant.
async fn effective_tables(db: &Database, round: &Document) -> Result<Vec<Assignment>> {
    let mut tables = stored_tables(round);
    if tables.is_empty() || text(round, "status") == "COMPLETED" {
        return Ok(tables);
    }
    let ids: Vec<_> = tables
        .iter()
        .map(|t| {
            group_id(
                text(round, "eventId"),
                count(round, "roundNumber") as i32,
                t.table_number,
            )
        })
        .collect();
    let mut rosters = load_owner_rosters(db, "group", ids.clone()).await?;
    for (t, id) in tables.iter_mut().zip(ids) {
        t.member_user_ids = ordered_accepted_ids(
            &mut rosters.remove(&id).unwrap_or_default(),
            &Document::new(),
            &HashSet::new(),
        );
    }
    Ok(tables)
}

fn remaining(session: &Document, now: OffsetDateTime) -> i64 {
    if text(session, "status") == "PAUSED" {
        return count(session, "pausedRemainingSeconds");
    }
    parse_instant(text(session, "phaseEndsAtIso"))
        .map(|end| (end - now).whole_seconds().max(0))
        .unwrap_or_default()
}

async fn state(
    db: &Database,
    user: &Document,
    event: &Document,
    session: &Document,
    requested: i32,
) -> Result<Option<MingleState>> {
    let id = text(session, "eventId");
    let actor = text(user, "userId");
    let manager = can_manage_event(db, id, user).await?;
    let accepted = profile_strings(&join_snapshot(db, id).await?, "acceptedMemberUserIds")
        .iter()
        .any(|u| u == actor);
    if !manager && !accepted {
        return Ok(None);
    }
    let config = configuration(event)?;
    let current = count(session, "currentRoundNumber") as i32;
    let requested = if requested > 0 { requested } else { current };
    let round = db
        .collection::<Document>(ROUNDS)
        .find_one(doc! {"eventId":id,"roundNumber":requested})
        .await?
        .unwrap_or_default();
    let n = if round.is_empty() {
        current
    } else {
        count(&round, "roundNumber") as i32
    };
    let mut visible = effective_tables(db, &round).await?;
    let own = visible
        .iter()
        .find(|t| t.member_user_ids.iter().any(|uid| uid == actor))
        .map(|t| t.table_number);
    if !manager {
        visible.retain(|t| Some(t.table_number) == own);
        visible.truncate(1);
    }
    let ids = visible
        .iter()
        .flat_map(|t| t.member_user_ids.iter().cloned())
        .collect();
    let users = profiles(db, ids, doc! {"name":1,"initials":1,"images":1}).await?;
    let tables = visible
        .into_iter()
        .map(|t| {
            let participants = t
                .member_user_ids
                .into_iter()
                .map(|user_id| {
                    let user = users.get(&user_id);
                    let name = user
                        .and_then(|u| first_non_blank([text(u, "name")]))
                        .unwrap_or(&user_id)
                        .to_owned();
                    let initials = user
                        .and_then(|u| first_non_blank([text(u, "initials")]))
                        .map(str::to_owned)
                        .unwrap_or_else(|| event_initials(&name, "?"));
                    let avatar_url =
                        user.and_then(|u| profile_strings(u, "images").into_iter().next());
                    MingleParticipant {
                        user_id,
                        name,
                        initials,
                        avatar_url,
                    }
                })
                .collect();
            MingleTable {
                table_number: t.table_number,
                sub_event_id: sub_id(n),
                member_owner_id: group_id(id, n, t.table_number),
                participants,
            }
        })
        .collect();
    Ok(Some(MingleState {
        event_id: id.into(),
        event_title: text(event, "title").into(),
        status: text(session, "status").into(),
        round_number: n,
        planned_rounds: count(&config, "plannedRounds") as i32,
        phase_started_at_iso: session.get_str("phaseStartedAtIso").ok().map(str::to_owned),
        phase_ends_at_iso: session.get_str("phaseEndsAtIso").ok().map(str::to_owned),
        remaining_seconds: remaining(session, OffsetDateTime::now_utc()),
        table_number: own,
        tables,
        can_manage: manager,
        waiting_for_table: own.is_none() && accepted,
        revision: count(session, "revision") as i32,
    }))
}
fn configuration(event: &Document) -> Result<Document> {
    event
        .get_document("mingleConfiguration")
        .map(normalize_mingle)
        .map_err(|_| conflict("MINGLE_CONFIGURATION_REQUIRED"))
}
pub async fn query_mingle(
    db: &Database,
    user: &Document,
    id: &str,
    round: i32,
) -> Result<Option<MingleState>> {
    let coll = db.collection::<Document>(SESSIONS);
    let mut sessions = if id.is_empty() {
        coll.find(doc! {"status":{"$in":["ROUND","BREAK","PAUSED"]}})
            .sort(doc! {"updatedAtIso":-1})
            .await?
    } else {
        coll.find(doc! {"eventId":id}).await?
    };
    while let Some(session) = sessions.try_next().await? {
        let Some(event) = mingle_event(db, text(&session, "eventId")).await? else {
            continue;
        };
        if text(&event, "workspaceGroupId") != text(user, "workspaceGroupId") {
            continue;
        }
        if let Some(result) = state(
            db,
            user,
            &event,
            &session,
            if id.is_empty() { 0 } else { round },
        )
        .await?
        {
            return Ok(Some(result));
        }
    }
    Ok(None)
}

use super::{
    activities_event_leaderboard::owner_roster_fields,
    activities_members::sync_accepted_owner_members, event_sync::priority_enabled,
};
use crate::domain::{
    affinity::service::user_affinity_edge::relevant_graph,
    events::{
        algorithm::{
            r#gen::event_generator_by_mingle::MingleRequest,
            stable_group_planner::StableGroupPlanner,
        },
        dto::mingle_dtos::MingleActionRequest,
    },
};
use mongodb::{
    IndexModel,
    bson::{self, oid::ObjectId},
    options::IndexOptions,
};
use myscoutee_base::{
    common::iso,
    domain::notifications::{NotificationDelivery, NotificationIntent},
};
pub async fn ensure_indexes(db: &Database) -> mongodb::error::Result<()> {
    let index = |keys: Document, name: &str, unique: bool| {
        IndexModel::builder()
            .keys(keys)
            .options(
                IndexOptions::builder()
                    .name(name.to_owned())
                    .unique(unique.then_some(true))
                    .build(),
            )
            .build()
    };
    db.collection::<Document>(SESSIONS)
        .create_indexes([
            index(doc! {"eventId":1}, "mingle_session_event", true),
            index(
                doc! {"status":1,"encountersPublished":1,"updatedAtIso":1},
                "mingle_session_encounters_due",
                false,
            ),
            index(
                doc! {"status":1,"phaseEndsAtIso":1},
                "mingle_session_status_due",
                false,
            ),
        ])
        .await?;
    db.collection::<Document>(ROUNDS)
        .create_indexes([
            index(
                doc! {"status":1,"meetingsProjected":1,"completedAtIso":1},
                "mingle_round_meetings_due",
                false,
            ),
            index(
                doc! {"eventId":1,"roundNumber":1},
                "mingle_round_event_number",
                true,
            ),
            index(
                doc! {"eventId":1,"status":1},
                "mingle_round_event_status",
                false,
            ),
        ])
        .await?;
    Ok(())
}

struct Plan {
    members: Vec<String>,
    tables: Vec<Assignment>,
}

async fn plan(db: &Database, event: &Document, config: &Document, n: i32) -> Result<Plan> {
    let id = text(event, "sourceId");
    let members = profile_strings(&join_snapshot(db, id).await?, "acceptedMemberUserIds");
    if members.len() < 2 {
        let mut e = conflict("MINGLE_MEMBERS_INSUFFICIENT");
        e.parameters = HashMap::from([("accepted", members.len()), ("required", 2)]);
        return Err(e);
    }
    let priority = priority_enabled(db, text(event, "workspaceGroupId")).await?;
    let group_size = count(config, "groupSize") as usize;
    let balance = config.get_bool("requireGenderBalance") == Ok(true);
    let mut q = MingleRequest {
        members: members.clone(),
        group_size,
        round: n as usize,
        balance,
        random: !priority,
        ..Default::default()
    };
    if priority {
        q.graph = StableGroupPlanner::new(relevant_graph(db, &members).await?);
    }
    if balance {
        let users = profiles(db, members.clone(), doc! {"gender":1}).await?;
        q.genders = users
            .into_iter()
            .map(|(uid, u)| (uid, text(&u, "gender").to_owned()))
            .collect()
    }
    let mut history = db
        .collection::<Document>(ROUNDS)
        .find(doc! {"eventId":id,"status":"COMPLETED"})
        .projection(doc! {"tables":1})
        .await?;
    while let Some(row) = history.try_next().await? {
        q.previous
            .extend(stored_tables(&row).into_iter().map(|t| t.member_user_ids));
    }
    let tables = q.generate();
    if tables.is_empty() {
        let mut e = conflict(if balance {
            "MINGLE_TABLE_ASSIGNMENT_UNAVAILABLE_GENDER_BALANCE"
        } else {
            "MINGLE_TABLE_ASSIGNMENT_UNAVAILABLE"
        });
        e.parameters = HashMap::from([("accepted", members.len()), ("groupSize", group_size)]);
        return Err(e);
    }
    Ok(Plan { members, tables })
}

fn write_error(e: mongodb::error::Error) -> MingleError {
    use mongodb::error::{ErrorKind, WriteFailure};
    if matches!(e.kind.as_ref(),ErrorKind::Write(WriteFailure::WriteError(w)) if w.code==11000) {
        conflict("MINGLE_STATE_CHANGED")
    } else {
        e.into()
    }
}
fn table_values(tables: &[Assignment]) -> Result<Bson> {
    bson::to_bson(tables).map_err(|_| StatusCode::SERVICE_UNAVAILABLE.into())
}

async fn finish_round(db: &Database, id: &str, n: i32, stamp: &str) -> Result<()> {
    let rounds = db.collection::<Document>(ROUNDS);
    let filter = doc! {"eventId":id,"roundNumber":n,"status":{"$ne":"COMPLETED"}};
    if let Some(round) = rounds.find_one(filter.clone()).await? {
        let tables = effective_tables(db, &round).await?;
        rounds.update_one(filter,doc!{"$set":{"status":"COMPLETED","completedAtIso":stamp,"tables":table_values(&tables)?}}).await?;
    }
    Ok(())
}

impl Plan {
    async fn start(&self, db: &Database, id: &str, actor: &str, stamp: &str, n: i32) -> Result<()> {
        db.collection::<Document>(ROUNDS).insert_one(doc!{"eventId":id,"roundNumber":n,"status":"ACTIVE","tables":table_values(&self.tables)?,"assignmentCreatedAtIso":stamp,"startedAtIso":stamp,"createdByUserId":actor}).await.map_err(write_error)?;
        let keys: Vec<_> = self
            .tables
            .iter()
            .map(|t| group_id(id, n, t.table_number))
            .collect();
        let current = owner_roster_fields(db, "group", keys.clone(), doc! {}).await?;
        for (table, key) in self.tables.iter().zip(keys) {
            let rows = current.get(&key).map(Vec::as_slice).unwrap_or_default();
            sync_accepted_owner_members(
                db,
                "group",
                &key,
                actor,
                &table.member_user_ids,
                rows,
                stamp,
            )
            .await?;
        }
        Ok(())
    }
    async fn notify(
        &self,
        outbox: &impl NotificationDelivery,
        event: &Document,
        actor: &str,
        n: i32,
    ) -> Result<()> {
        let id = text(event, "sourceId");
        let logo = "/assets/logo/heart.webp";
        let send = async |recipients: Vec<String>, table: i32| -> Result<()> {
            if recipients.is_empty() {
                return Ok(());
            }
            let mut intent = NotificationIntent {
                entity_type: "event".into(),
                entity_id: id.into(),
                recipient_scope: "mingle-table".into(),
                recipient_user_ids: recipients,
                created_user: actor.into(),
                click_url: format!("/game?mingleEventId={id}"),
                icon_url: first_non_blank([text(event, "imageUrl")])
                    .unwrap_or(logo)
                    .into(),
                badge_url: logo.into(),
                payload: [
                    ("eventId".into(), id.to_owned()),
                    ("roundNumber".into(), n.to_string()),
                    ("mingle".into(), "true".into()),
                ]
                .into_iter()
                .collect(),
                ..Default::default()
            };
            if table > 0 {
                intent.r#type = "mingle-table-assignment".into();
                intent.tag = format!("mingle-table-{id}-{n}");
                intent.title = "Your Speed meeting table is ready".into();
                intent.body = format!("Go to Table {table} for round {n}.");
                intent
                    .payload
                    .insert("tableNumber".into(), table.to_string());
            } else {
                intent.r#type = "mingle-table-waiting".into();
                intent.tag = format!("mingle-waiting-{id}-{n}");
                intent.title = "Speed meeting round started".into();
                intent.body = "Waiting for a table assignment.".into();
            }
            outbox
                .enqueue(&intent)
                .await
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
            Ok(())
        };
        let mut seated = HashSet::from([actor]);
        for table in &self.tables {
            seated.extend(table.member_user_ids.iter().map(String::as_str));
            send(
                table
                    .member_user_ids
                    .iter()
                    .filter(|uid| *uid != actor)
                    .cloned()
                    .collect(),
                table.table_number,
            )
            .await?;
        }
        send(
            self.members
                .iter()
                .filter(|uid| !seated.contains(uid.as_str()))
                .cloned()
                .collect(),
            0,
        )
        .await
    }
}

use super::event_member_invites::event_join_lock;
use time::Duration;

pub async fn apply_mingle(
    db: &Database,
    user: &Document,
    outbox: &impl NotificationDelivery,
    q: MingleActionRequest,
) -> Result<Option<MingleState>> {
    let id = q.event_id.as_deref().unwrap_or_default().trim();
    let event = mingle_event(db, id)
        .await?
        .filter(|e| text(e, "workspaceGroupId") == text(user, "workspaceGroupId"))
        .ok_or_else(|| failure(StatusCode::NOT_FOUND, "MINGLE_EVENT_NOT_FOUND"))?;
    if !can_manage_event(db, id, user).await? {
        return Err(failure(StatusCode::FORBIDDEN, "MINGLE_MANAGE_FORBIDDEN"));
    }
    let _guard = event_join_lock(id).lock().await;
    let action = q
        .action
        .as_deref()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let session = change_mingle(
        db,
        outbox,
        Some(&event),
        id,
        text(user, "userId"),
        &action,
        q.expected_revision,
        OffsetDateTime::now_utc(),
        false,
    )
    .await?;
    state(db, user, &event, &session, 0).await
}

fn phase(session: &mut Document, status: &str, now: OffsetDateTime, duration: Duration) {
    session.extend(doc!{"status":status,"phaseStartedAtIso":iso(now),"phaseEndsAtIso":iso(now+duration),"pausedFromStatus":null,"pausedRemainingSeconds":null});
}

pub(super) async fn change_mingle(
    db: &Database,
    outbox: &impl NotificationDelivery,
    event: Option<&Document>,
    id: &str,
    actor: &str,
    action: &str,
    expected: Option<i32>,
    now: OffsetDateTime,
    automatic: bool,
) -> Result<Document> {
    let coll = db.collection::<Document>(SESSIONS);
    let stored = coll.find_one(doc! {"eventId":id}).await?;
    let new = stored.is_none();
    let mut session = stored.unwrap_or_default();
    let revision = count(&session, "revision") as i32;
    if expected.is_some_and(|v| v != revision) {
        return Err(conflict("MINGLE_STATE_CHANGED"));
    }
    let status = text(&session, "status").to_owned();
    let timed = matches!(status.as_str(), "ROUND" | "BREAK");
    if automatic
        && (!timed || parse_instant(text(&session, "phaseEndsAtIso")).is_none_or(|end| end > now))
    {
        return Ok(session);
    }
    let action = if automatic && event.is_none() {
        "complete"
    } else {
        action
    };
    match action {
        "start" if timed || status == "PAUSED" => return Ok(session),
        "start" => {}
        "next" | "advance" | "pause" | "resume" | "complete" | "stop" => {
            if new {
                return Err(conflict("MINGLE_SESSION_NOT_STARTED"));
            }
        }
        _ => {
            return Err(failure(
                StatusCode::BAD_REQUEST,
                "MINGLE_ACTION_UNSUPPORTED",
            ));
        }
    }
    let mut n = count(&session, "currentRoundNumber") as i32;
    let stamp = iso(now);
    let mut assignment = None;
    let mut complete = matches!(action, "complete" | "stop");
    match action {
        "pause" => {
            if !timed {
                return Ok(session);
            }
            let seconds = remaining(&session, now);
            session.extend(doc!{"pausedFromStatus":&status,"pausedRemainingSeconds":seconds,"status":"PAUSED","phaseEndsAtIso":null});
        }
        "resume" => {
            if status != "PAUSED" {
                return Ok(session);
            }
            let next = if text(&session, "pausedFromStatus") == "BREAK" {
                "BREAK"
            } else {
                "ROUND"
            };
            let seconds = remaining(&session, now);
            phase(&mut session, next, now, Duration::seconds(seconds));
        }
        "start" | "next" | "advance" => {
            let event =
                event.ok_or_else(|| failure(StatusCode::NOT_FOUND, "MINGLE_EVENT_NOT_FOUND"))?;
            let config = configuration(event)?;
            let start = action == "start" || status == "COMPLETED" && !automatic;
            if !start && !timed {
                return Err(conflict("MINGLE_STATE_CANNOT_ADVANCE"));
            }
            if i64::from(n) + 1 > count(&config, "plannedRounds") {
                if start {
                    return Err(conflict("MINGLE_ROUND_LIMIT_REACHED"));
                }
                complete = true;
            } else if status == "ROUND" {
                finish_round(db, id, n, &stamp).await?;
                phase(
                    &mut session,
                    "BREAK",
                    now,
                    Duration::minutes(count(&config, "breakDurationMinutes")),
                );
            } else {
                n += 1;
                let tables = plan(db, event, &config, n).await?;
                tables.start(db, id, actor, &stamp, n).await?;
                session.insert("currentRoundNumber", n);
                phase(
                    &mut session,
                    "ROUND",
                    now,
                    Duration::minutes(count(&config, "roundDurationMinutes")),
                );
                assignment = Some(tables);
            }
        }
        _ => {}
    }
    if complete {
        if status == "COMPLETED" {
            return Ok(session);
        }
        if status == "ROUND" || status == "PAUSED" && text(&session, "pausedFromStatus") == "ROUND"
        {
            finish_round(db, id, n, &stamp).await?;
        }
        phase(&mut session, "COMPLETED", now, Duration::ZERO);
        session.insert("phaseEndsAtIso", Bson::Null);
        session.insert("encountersPublished", false);
    }
    session.extend(doc! {"revision":revision+1,"updatedAtIso":&stamp,"updatedByUserId":actor});
    if new {
        session.extend(doc!{"_id":ObjectId::new(),"eventId":id,"documentVersion":0_i64,"createdAtIso":&stamp,"createdByUserId":actor});
        coll.insert_one(&session).await.map_err(write_error)?;
    } else {
        let filter =
            doc! {"_id":session.get("_id"),"documentVersion":session.get("documentVersion")};
        let version = session
            .get_i64("documentVersion")
            .or_else(|_| session.get_i32("documentVersion").map(i64::from))
            .unwrap_or(-1);
        session.insert("documentVersion", version + 1);
        if coll
            .replace_one(filter, &session)
            .await
            .map_err(write_error)?
            .matched_count
            != 1
        {
            return Err(conflict("MINGLE_STATE_CHANGED"));
        }
    }
    if let (Some(tables), Some(event)) = (assignment, event) {
        tables.notify(outbox, event, actor, n).await?;
    }
    Ok(session)
}
