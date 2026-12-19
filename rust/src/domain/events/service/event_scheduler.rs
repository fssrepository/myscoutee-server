use super::{
    activities_members::text, event_invite_notification::notify_invitees,
    event_join::join_snapshot, event_member_invites::persist_event_invites,
    event_ownership::stored_status,
};
use crate::domain::{
    access::security::member_policy_facts::event_member_allowed,
    accounts::service::user_activity_counters::refresh_event_counters,
    affinity::service::user_affinity_edge::{campaign_graphs, relevant_graph},
    events::algorithm::stable_group_planner::StableGroupPlanner,
    groups::{api::base_groups::BASE_IDS, service::group_directory::workspaces},
};
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    Database, IndexModel,
    bson::{Document, doc},
    error::Error,
    options::IndexOptions,
};
use myscoutee_base::{
    common::{distinct_ids, iso, redis::Client, security::crypto::signatures::sha256},
    domain::{
        accounts::{count, profile_strings},
        administration::{AdminTelemetryEvent, service::admin_telemetry},
        notifications::Outbox,
    },
};
use std::collections::HashMap;
use time::OffsetDateTime;

fn storage(_: Error) -> StatusCode {
    StatusCode::SERVICE_UNAVAILABLE
}

pub async fn ensure_plan_index(db: &Database) -> Result<(), Error> {
    db.collection::<Document>("schedulerPlanMarkers")
        .create_index(
            IndexModel::builder()
                .keys(doc! {"syncKey":1})
                .options(
                    IndexOptions::builder()
                        .name("scheduler_plan_marker_sync_key".to_owned())
                        .sparse(true)
                        .unique(true)
                        .build(),
                )
                .build(),
        )
        .await?;
    Ok(())
}

pub(super) fn user_fingerprint(sorted_ids: &[String]) -> String {
    if sorted_ids.is_empty() {
        String::new()
    } else {
        sha256(sorted_ids.join("|").as_bytes())
            .trim_start_matches("sha256:")
            .to_owned()
    }
}

pub(super) fn plan_marker_key(wrapper: &str, action: &str, owner: &str, scope: &str) -> String {
    format!("scheduler:{wrapper}:{action}:{owner}:{scope}")
}

pub(super) async fn record_plan_marker(
    db: &Database,
    wrapper: &str,
    action: &str,
    owner: &str,
    scope: &str,
    ids: &[String],
) -> Result<(), Error> {
    let mut users = distinct_ids(ids.iter().map(String::as_str));
    users.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    let key = plan_marker_key(wrapper, action, owner, scope);
    let fingerprint = user_fingerprint(&users);
    let markers = db.collection::<Document>("schedulerPlanMarkers");
    let filter = doc! {"syncKey":key};
    if let Some(previous) = markers.find_one(filter.clone()).await?
        && previous.get_str("fingerprint") == Ok(fingerprint.as_str())
        && profile_strings(&previous, "userIds") == users
    {
        return Ok(());
    }
    let fields = doc! {"wrapperType":wrapper,"actionType":action,"ownerId":owner,"scopeId":scope,"fingerprint":fingerprint,"userIds":users,"updatedDate":iso(OffsetDateTime::now_utc()),"updatedUser":"scheduler"};
    markers
        .update_one(filter, doc! {"$set":fields})
        .upsert(true)
        .await?;
    Ok(())
}

struct PriorityEvent {
    event: Document,
    locked: Vec<String>,
    spots: usize,
}

pub(super) async fn scheduler_events(
    db: &Database,
    filter: Document,
    stages: bool,
) -> Result<Vec<Document>, Error> {
    let mut fields = doc! {"sourceId":1,"creatorUserId":1,"workspaceGroupId":1,"status":1,"acceptedMembers":1,"campaignId":1,"autoInviter":1,"capacityTotal":1,"title":1,"imageUrl":1,"location":1,"updatedDate":1,"createdDate":1,"startAtIso":1,"admins":1,"pricing":1};
    if stages {
        for k in [
            "mode",
            "mingleConfiguration",
            "subEvents",
            "subEventDefinitions",
            "subEventsEnabled",
            "endAtIso",
            "capacityMin",
            "capacityMax",
            "timeframe",
            "creatorName",
            "creatorGender",
            "creatorCity",
            "creatorInitials",
            "distanceKm",
            "locationCoordinates",
            "locationGeo",
            "parentEventId",
            "generated",
            "slotTemplateId",
            "eventType",
        ] {
            fields.insert(k, 1);
        }
    }
    let mut rows = db
        .collection::<Document>("events")
        .find(filter)
        .projection(fields)
        .await?;
    let mut selected = HashMap::<String, usize>::new();
    let mut canonical = Vec::<Document>::new();
    let rank = |e: &Document| (stored_status(e) == "A", count(e, "acceptedMembers").max(0));
    while let Some(event) = rows.try_next().await? {
        let id = text(&event, "sourceId");
        if id.is_empty() {
            continue;
        }
        if let Some(&i) = selected.get(id) {
            if rank(&event) >= rank(&canonical[i]) {
                canonical[i] = event
            }
        } else {
            selected.insert(id.to_owned(), canonical.len());
            canonical.push(event);
        }
    }
    Ok(canonical)
}

// Pending invitations reserve seats. Pending requests only exclude their owners from selection.
async fn priority_snapshot(db: &Database, event: Document) -> Result<PriorityEvent, StatusCode> {
    let snapshot = join_snapshot(db, text(&event, "sourceId")).await?;
    let accepted = profile_strings(&snapshot, "acceptedMemberUserIds");
    let pending = profile_strings(&snapshot, "pendingMemberUserIds");
    let reserved = profile_strings(&snapshot, "invitedMemberUserIds")
        .iter()
        .filter(|uid| !accepted.contains(uid))
        .count();
    let spots =
        (count(&event, "capacityTotal").max(0) as usize).saturating_sub(accepted.len() + reserved);
    let locked = distinct_ids(
        std::iter::once(text(&event, "creatorUserId"))
            .chain(accepted.iter().chain(&pending).map(String::as_str)),
    );
    Ok(PriorityEvent {
        event,
        locked,
        spots,
    })
}

pub async fn generate_priority_plans(
    outbox: &Outbox<'_>,
    client: &Client,
    filter: Document,
) -> Result<usize, StatusCode> {
    let db = outbox.db;
    let events = scheduler_events(db, filter, false).await.map_err(storage)?;
    if events.is_empty() {
        return Ok(0);
    }
    let spaces = distinct_ids(events.iter().map(|e| text(e, "workspaceGroupId")));
    let directory = workspaces(db, Some(&spaces)).await.map_err(storage)?;
    let mut plans = Vec::new();
    let mut required = Vec::new();
    for event in events {
        let space = text(&event, "workspaceGroupId");
        if (space != BASE_IDS[1]
            && directory.get(space).and_then(|s| s.base_id.as_deref()) == Some(BASE_IDS[1]))
            || event.get_bool("autoInviter") != Ok(true)
            || stored_status(&event) != "A"
        {
            continue;
        }
        let plan = priority_snapshot(db, event).await?;
        required.extend(plan.locked.iter().cloned());
        if plan.spots > 0 {
            plans.push(plan);
        }
    }
    if plans.is_empty() {
        return Ok(0);
    }
    let ids = distinct_ids(plans.iter().map(|p| text(&p.event, "sourceId")));
    let mut excluded = db
        .collection::<Document>("activityMembers")
        .find(doc! {"ownerType":"event","ownerId":{"$in":ids},"status":"disqualified"})
        .projection(doc! {"ownerId":1,"userId":1})
        .await
        .map_err(storage)?;
    let mut disqualified = HashMap::<String, Vec<String>>::new();
    while let Some(row) = excluded.try_next().await.map_err(storage)? {
        disqualified
            .entry(text(&row, "ownerId").into())
            .or_default()
            .push(text(&row, "userId").to_owned());
    }
    let campaigns = distinct_ids(plans.iter().map(|p| text(&p.event, "campaignId")));
    let mut graphs = campaign_graphs(db, &campaigns).await.map_err(storage)?;
    graphs.insert(
        String::new(),
        relevant_graph(db, &distinct_ids(required.iter().map(String::as_str)))
            .await
            .map_err(storage)?,
    );
    let planners: HashMap<_, _> = graphs
        .into_iter()
        .map(|(key, graph)| (key, StableGroupPlanner::new(graph)))
        .collect();
    let users = distinct_ids(planners.values().flat_map(StableGroupPlanner::users));
    if users.is_empty() {
        return Ok(0);
    }
    let mut profiles = db
        .collection::<Document>("users")
        .find(doc! {"userId":{"$in":users}})
        .projection(doc! {"userId":1,"workspaceGroupId":1,"profileStatus":1,"status":1})
        .await
        .map_err(storage)?;
    let mut by_id = HashMap::<String, Document>::new();
    while let Some(u) = profiles.try_next().await.map_err(storage)? {
        by_id.insert(text(&u, "userId").into(), u);
    }
    let mut total = 0;
    for mut plan in plans {
        let event = &plan.event;
        let Some(planner) = planners.get(text(event, "campaignId")) else {
            continue;
        };
        let id = text(event, "sourceId");
        let creator = text(event, "creatorUserId");
        let Some(actor) = by_id.get(creator) else {
            continue;
        };
        let mut candidates = planner
            .users()
            .filter(|uid| {
                by_id.get(*uid).is_some_and(|u| {
                    u.get("workspaceGroupId") == event.get("workspaceGroupId")
                        && !matches!(text(u, "profileStatus"), "inactive" | "blocked" | "deleted")
                })
            })
            .map(str::to_owned)
            .collect::<Vec<_>>();
        candidates.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
        if let Some(ids) = disqualified.remove(id) {
            plan.locked.extend(ids)
        }
        let invited = planner.plan_invite_batch(&candidates, &plan.locked, plan.spots);
        if invited.is_empty()
            || !event_member_allowed(db, "event.member.invite", id, actor)
                .await
                .map_err(storage)?
        {
            continue;
        }
        let saved = persist_event_invites(db, creator, id, &invited, Some(event)).await?;
        if saved.invited.is_empty() {
            continue;
        }
        admin_telemetry::record(
            client,
            outbox.demo,
            None,
            AdminTelemetryEvent {
                event_key: "event.member.invited".into(),
                domain: "events".into(),
                entity_id: id.into(),
                actor_user_id: creator.into(),
                amount: Some(saved.invited.len() as i64),
                ..Default::default()
            },
        )
        .await;
        refresh_event_counters(db, &saved.invited)
            .await
            .map_err(storage)?;
        record_plan_marker(db, "priority", "invite-batch", id, id, &saved.invited)
            .await
            .map_err(storage)?;
        notify_invitees(outbox, event, &saved.invited, creator).await?;
        total += saved.invited.len();
    }
    Ok(total)
}

use myscoutee_base::{
    common::changes::{Changes, Subscription},
    domain::{
        accounts::AccountLogin,
        notifications::service::notification_rule_registry::{
            JobAdmission, JobRule, NotificationRuleRegistry,
        },
    },
};
use std::{sync::Arc, time::Duration};
use tokio::time::Instant;

use myscoutee_base::domain::{
    chat::{controller::chats::ChatState, service::chat::Chats},
    notifications::{NotificationDelivery, service::notification_rule_registry::JobRun},
};
const INVITE_RULE: &str = "event-auto-inviter";
pub(crate) const RANDOM_RULE: &str = "event-random-groups";

pub fn watch_jobs(
    stream: &Changes,
    registry: Arc<NotificationRuleRegistry>,
    login: Arc<AccountLogin>,
    client: Client,
    state: ChatState,
) {
    for (name, delay_env) in [
        (INVITE_RULE, "EVENTS_WAITLIST_INVITER_CHECK_DELAY_MS"),
        (RANDOM_RULE, "EVENTS_SCHEDULER_CHECK_DELAY_MS"),
    ] {
        if name == INVITE_RULE
            && std::env::var("EVENTS_WAITLIST_INVITER_ENABLED")
                .is_ok_and(|v| matches!(v.to_ascii_lowercase().as_str(), "false" | "0" | "f"))
        {
            continue;
        }
        let delay = std::env::var(delay_env)
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|v| *v > 0)
            .unwrap_or(60000);
        let registry = registry.clone();
        let login = login.clone();
        let client = client.clone();
        let state = state.clone();
        stream.watch(Subscription {
            name,
            collections: vec!["notificationRuleConfigs"],
            fields: vec!["enabled", "timing", "scheduleSlots", "parameters"],
            before_wakeup: None,
            disconnect: None,
            run: Arc::new(move || {
                let registry = registry.clone();
                let login = login.clone();
                let client = client.clone();
                let state = state.clone();
                Box::pin(async move {
                    let outbox = login.roles(registry.demo).outbox;
                    if name == INVITE_RULE {
                        run_invitations(&registry, outbox, &client).await?
                    } else {
                        let profile = Document::new();
                        let chat =
                            state.for_profile(&registry.db, &client, registry.demo, &profile);
                        let reviewed =
                            run_tournament_review(&registry, login.roles(registry.demo).outbox)
                                .await;
                        let assigned = run_random_groups(&registry, outbox, &chat).await;
                        let expired = run_event_job(
                            &registry,
                            login.roles(registry.demo).outbox,
                            EventJob::Expiry(&client),
                        )
                        .await;
                        reviewed.and(assigned).and(expired)?;
                    }
                    Ok(Some(Instant::now() + Duration::from_millis(delay)))
                })
            }),
        });
    }
}

pub async fn run_tournament_review(
    registry: &Arc<NotificationRuleRegistry>,
    outbox: Outbox<'_>,
) -> Result<(), Error> {
    run_event_job(registry, outbox, EventJob::Tournament).await
}

enum EventJob<'a> {
    Expiry(&'a Client),
    Tournament,
    Invitations(&'a Client),
    Random(&'a Chats<'a>),
}
pub async fn run_invitations(
    registry: &Arc<NotificationRuleRegistry>,
    outbox: Outbox<'_>,
    client: &Client,
) -> Result<(), Error> {
    run_event_job(registry, outbox, EventJob::Invitations(client)).await
}
pub async fn run_random_groups(
    registry: &Arc<NotificationRuleRegistry>,
    outbox: Outbox<'_>,
    chat: &Chats<'_>,
) -> Result<(), Error> {
    run_event_job(registry, outbox, EventJob::Random(chat)).await
}
async fn run_event_job(
    registry: &Arc<NotificationRuleRegistry>,
    outbox: Outbox<'_>,
    task: EventJob<'_>,
) -> Result<(), Error> {
    let (key, started, completed, failed, unit) = match task {
        EventJob::Expiry(_) => (
            "event-counter-expiry",
            "Scanning expired event counters.",
            "",
            "Event counter expiry pass failed.",
            "admin.jobs.table.affected",
        ),
        EventJob::Tournament => (
            "event-tournament-review",
            "Scheduled tournament review started.",
            "Reviewed scheduled tournament stages and synchronized advancing members.",
            "Scheduled tournament review failed.",
            "admin.jobs.table.affected",
        ),
        EventJob::Invitations(_) => (
            INVITE_RULE,
            "Scheduled event auto-inviter started.",
            "Processed scheduled wait-list and automatic invitations.",
            "Unable to process scheduled wait-list and automatic invitations.",
            "admin.jobs.table.affected",
        ),
        EventJob::Random(_) => (
            RANDOM_RULE,
            "admin.jobs.run.detail.scheduled.random.started",
            "admin.jobs.run.detail.generated.scheduled",
            "admin.jobs.run.detail.matched.failed",
            "admin.jobs.table.users",
        ),
    };
    let mut failure = None;
    for job in registry.configured_groups(key).await? {
        let run = match job
            .begin(
                JobAdmission::Scheduled,
                started,
                if matches!(task, EventJob::Expiry(_)) {
                    key
                } else {
                    "scheduler"
                },
                OffsetDateTime::now_utc(),
            )
            .await
        {
            Ok(Some(run)) => run,
            Ok(None) => continue,
            Err(err) => {
                failure = Some(err);
                continue;
            }
        };
        let scoped = Outbox {
            group: job.group.as_deref(),
            ..outbox
        };
        let mut detail = None;
        let outcome = match run.claim_pending().await {
            Ok(_) => match task {
                EventJob::Expiry(client) => super::event_counter_expiry::run(&scoped, client)
                    .await
                    .map(|(count, msg)| {
                        detail = Some(msg);
                        count
                    }),
                EventJob::Tournament => run_tournament_group(&scoped, run.started).await,
                EventJob::Invitations(client) => run_invitation_group(&scoped, client).await,
                EventJob::Random(chat) => assign_random_groups(&scoped, &run, chat)
                    .await
                    .map(|(_, users)| users),
            },
            Err(err) => Err(err),
        };
        match outcome {
            Ok(total) => {
                if let Err(err) = run
                    .finish(
                        total as i32,
                        "completed",
                        detail.as_deref().unwrap_or(completed),
                    )
                    .await
                {
                    failure = Some(err)
                }
            }
            Err(err) => {
                let restored = run.restore_pending(unit).await;
                let finished = run.finish(0, "failed", failed).await;
                failure = Some(restored.err().or_else(|| finished.err()).unwrap_or(err));
            }
        }
    }
    failure.map_or(Ok(()), Err)
}

async fn run_tournament_group(
    outbox: &Outbox<'_>,
    started: OffsetDateTime,
) -> Result<usize, Error> {
    use super::{
        event_job_queries::event_workspace_criteria, event_scheduler_groups::sync_advancing,
        event_scheduler_review::review_tournament_stages,
    };
    let scope = event_workspace_criteria(outbox.db, outbox.group).await?;
    let reviewed = review_tournament_stages(outbox.db, &scope, started).await?;
    Ok(reviewed + sync_advancing(outbox, &scope).await?)
}

pub(crate) async fn assign_random_groups(
    outbox: &Outbox<'_>,
    run: &JobRun,
    chat: &Chats<'_>,
) -> Result<(usize, usize), Error> {
    use super::{
        event_job_queries::event_workspace_criteria,
        event_scheduler_groups::{GroupTotals, generate_plans},
    };
    let scope = event_workspace_criteria(outbox.db, outbox.group).await?;
    let mut filter = doc! {"workspaceGroupId":scope};
    let ids = distinct_ids(
        run.config
            .parameters
            .iter()
            .filter(|p| p.key.trim() == "jobs.process.randomGroups.sourceEventIds")
            .flat_map(|p| {
                p.text_value
                    .split(|c: char| c == ',' || c == ';' || c.is_whitespace())
            }),
    );
    if !ids.is_empty() {
        filter.insert("sourceId", doc! {"$in":ids});
    }
    let mut totals = GroupTotals::default();
    let notices = generate_plans(chat, filter, false, Some(&mut totals))
        .await
        .map_err(Error::custom)?;
    for n in notices {
        outbox
            .enqueue(&n)
            .await
            .map_err(|e| Error::custom(e.to_string()))?;
    }
    Ok((totals.plans, totals.users.len()))
}

async fn run_invitation_group(outbox: &Outbox<'_>, client: &Client) -> Result<usize, Error> {
    use super::{
        event_job_queries::{event_owner_filter, event_workspace_criteria},
        event_join::join_event_record,
        event_waitlist::sweep_waitlist,
    };
    let db = outbox.db;
    let scope = event_workspace_criteria(db, outbox.group).await?;
    let mut pipeline = vec![
        doc! {"$match":{"ownerType":"event","status":"pending","requestKind":{"$in":["waitlist","waitlist-invite"]}}},
        doc! {"$group":{"_id":"$ownerId"}},
    ];
    pipeline.extend(event_owner_filter("_id", &scope));
    let mut cursor = db
        .collection::<Document>("activityMembers")
        .aggregate(pipeline)
        .await?;
    let mut total = 0;
    while let Some(row) = cursor.try_next().await? {
        let id = text(&row, "_id");
        let Some(event) = join_event_record(db, id, false)
            .await
            .map_err(Error::custom)?
        else {
            continue;
        };
        if !text(&event, "cancelledAtIso").is_empty() {
            continue;
        }
        total += sweep_waitlist(db, outbox, &event)
            .await
            .map_err(Error::custom)?;
    }
    let count = generate_priority_plans(
        outbox,
        client,
        doc! {"autoInviter":true,"workspaceGroupId":scope},
    )
    .await
    .map_err(Error::custom)?;
    Ok(total + count)
}

pub(super) async fn run_scheduled_groups(
    registry: &Arc<NotificationRuleRegistry>,
    outbox: Outbox<'_>,
    rule: &str,
    failed: &str,
    process: impl AsyncFn(&Outbox<'_>) -> Result<(), Error>,
) -> Result<(), Error> {
    let mut failure = None;
    for job in registry.configured_groups(rule).await? {
        let scoped = Outbox {
            group: job.group.as_deref(),
            ..outbox
        };
        if let Err(err) = run_scheduled_group(&job, failed, process(&scoped)).await {
            failure = Some(err)
        }
    }
    failure.map_or(Ok(()), Err)
}

pub(crate) async fn run_scheduled_group(
    job: &JobRule,
    failed: &str,
    process: impl Future<Output = Result<(), Error>>,
) -> Result<(), Error> {
    let Some(run) = job
        .begin(
            JobAdmission::Scheduled,
            "Scheduled processing started.",
            &job.key,
            OffsetDateTime::now_utc(),
        )
        .await?
    else {
        return Ok(());
    };
    if let Err(err) = process.await {
        let _ = run.finish(0, "failed", failed).await;
        return Err(err);
    }
    run.finish(0, "completed", "Scheduled processing completed.")
        .await?;
    Ok(())
}
