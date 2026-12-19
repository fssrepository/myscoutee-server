use super::scheduled_notification_delivery::deliver_event;
use crate::domain::{
    accounts::service::account_inactivity::inactivate,
    feedback::service::feedback_evaluation::prepare_snapshot,
};
use futures_util::TryStreamExt;
use mongodb::{
    Database, IndexModel,
    bson::{Document, doc},
    error::Result,
    options::{IndexOptions, ReturnDocument},
};
use myscoutee_base::domain::{
    accounts::service::profile_status_work::StatusObserver,
    localization::{Cache, Catalog},
};
use myscoutee_base::{
    common::{
        changes::{Changes, Subscription},
        iso, parse_exact_instant,
    },
    domain::{
        accounts::AccountLogin,
        notifications::{
            Outbox,
            service::notification_rule_registry::{
                JobAdmission, JobRule, NotificationRuleRegistry, adjust_pending_count,
            },
        },
    },
};
use std::sync::Arc;
use time::{Duration, OffsetDateTime};
use tokio::time::Instant;
use uuid::Uuid;

pub(super) const TASKS: &str = "scheduledMessageTasks";
const RUNS: &str = "scheduledMessageRuns";
pub(super) const ACTOR: &str = "scheduled-message-task";
const AUDIT: &str = "scheduled-message-audit";
pub(super) const PREPARE: &str = "case.feedback.prepare";

pub async fn ensure_indexes(db: &Database) -> Result<()> {
    let index = |keys: Document, name: &str, unique: bool, sparse: bool| {
        let mut opts = IndexOptions::default();
        opts.name = Some(name.to_owned());
        opts.unique = unique.then_some(true);
        opts.sparse = sparse.then_some(true);
        IndexModel::builder().keys(keys).options(opts).build()
    };
    db.collection::<Document>(TASKS)
        .create_indexes([
            index(
                doc! {"taskKey":1},
                "scheduled_message_task_key",
                true,
                false,
            ),
            index(
                doc! {"syncKey":1},
                "scheduled_message_task_sync_key",
                true,
                true,
            ),
            index(
                doc! {"baseGroupId":1,"status":1,"dueAtIso":1},
                "scheduled_message_group_status_due",
                false,
                false,
            ),
            index(
                doc! {"status":1,"dueAtIso":1},
                "scheduled_message_task_status_due",
                false,
                false,
            ),
            index(
                doc! {"actionKey":1,"dueAtIso":1},
                "scheduled_message_task_action_due",
                false,
                false,
            ),
        ])
        .await?;
    db.collection::<Document>(RUNS)
        .create_indexes([
            index(doc! {"runId":1}, "scheduled_message_run_id", true, false),
            index(
                doc! {"ruleKey":1,"startedAtIso":-1},
                "scheduled_message_run_rule_started",
                false,
                false,
            ),
        ])
        .await?;
    db.collection::<Document>("scheduledMessageDeliveries")
        .create_indexes([
            index(
                doc! {"runId":1,"userId":1},
                "scheduled_message_delivery_run_user",
                false,
                false,
            ),
            index(
                doc! {"ruleKey":1,"createdDate":-1},
                "scheduled_message_delivery_rule_created",
                false,
                false,
            ),
        ])
        .await?;
    db.collection::<Document>("emailOutbox")
        .create_indexes([
            index(doc! {"syncKey":1}, "email_outbox_sync_key", true, true),
            index(
                doc! {"status":1,"scheduledAt":1},
                "email_outbox_status_schedule",
                false,
                false,
            ),
            index(
                doc! {"userId":1,"ruleKey":1,"createdDate":-1},
                "email_outbox_user_rule_created",
                false,
                false,
            ),
        ])
        .await?;
    Ok(())
}

pub fn watch(
    stream: &Changes,
    registry: Arc<NotificationRuleRegistry>,
    login: Arc<AccountLogin>,
    observer: StatusObserver,
    labels: Cache,
) {
    stream.watch(Subscription {
        name: "scheduled-messages",
        collections: vec![TASKS, "notificationRuleConfigs"],
        fields: vec![
            "status",
            "suspended",
            "dueAtIso",
            "enabled",
            "timing",
            "scheduleSlots",
        ],
        before_wakeup: None,
        disconnect: None,
        run: Arc::new(move || {
            let registry = registry.clone();
            let login = login.clone();
            let labels = labels.snapshot();
            let observer = observer.clone();
            Box::pin(async move {
                run(
                    &registry,
                    login.roles(registry.demo).outbox,
                    &observer,
                    &labels,
                )
                .await
            })
        }),
    });
}

async fn enabled(rule: &JobRule) -> Result<bool> {
    Ok(rule
        .find()
        .await?
        .is_some_and(|cfg| cfg.enabled == Some(true)))
}

pub(super) fn detail<'a>(labels: &'a Catalog, key: &str) -> &'a str {
    labels
        .message("en", &format!("admin.jobs.run.detail.message.{key}"))
        .unwrap_or_default()
}

pub async fn run(
    registry: &Arc<NotificationRuleRegistry>,
    outbox: Outbox<'_>,
    observer: &StatusObserver,
    labels: &Catalog,
) -> Result<Option<Instant>> {
    let mut next: Option<Instant> = None;
    let lookahead = Duration::milliseconds(
        std::env::var("SCHEDULED_MESSAGES_WORKER_LOOKAHEAD_MS")
            .ok()
            .and_then(|v| v.parse::<i64>().ok())
            .filter(|v| *v > 0 && *v <= i64::MAX / 1_000_000)
            .unwrap_or(60000),
    );
    for job in registry.configured_groups("scheduled-messages").await? {
        if !enabled(&job).await? {
            continue;
        }
        let now = OffsetDateTime::now_utc();
        let poll = job
            .begin(
                JobAdmission::Scheduled,
                detail(labels, "poll.started"),
                ACTOR,
                now,
            )
            .await?;
        let filter = doc! {"baseGroupId":job.group.as_deref(),"status":"scheduled","suspended":{"$ne":true},"dueAtIso":{"$ne":null}};
        let result: Result<Vec<Document>> = async {
            registry
                .db
                .collection::<Document>(TASKS)
                .find(filter)
                .sort(doc! {"dueAtIso":1})
                .limit(50)
                .projection(doc! {"taskKey":1,"dueAtIso":1})
                .await?
                .try_collect()
                .await
        }
        .await;
        let rows = match result {
            Ok(rows) => rows,
            Err(err) => {
                if let Some(run) = poll {
                    run.finish(0, "failed", detail(labels, "poll.failed"))
                        .await?;
                }
                return Err(err);
            }
        };
        let due_at = |row: &Document| row.get_str("dueAtIso").ok().and_then(parse_exact_instant);
        if let Some(run) = poll {
            let count = rows
                .iter()
                .filter_map(due_at)
                .filter(|at| *at <= now + lookahead)
                .count();
            run.finish(count as i32, "completed", detail(labels, "poll.completed"))
                .await?;
        }
        let outbox = Outbox {
            group: job.group.as_deref(),
            ..outbox
        };
        for row in &rows {
            let Some(at) = due_at(row) else { continue };
            if at > now {
                let wake = if at > now + lookahead {
                    at - lookahead
                } else {
                    at
                };
                let at = Instant::now() + (wake - now).unsigned_abs();
                next = Some(next.map_or(at, |n| n.min(at)));
                break;
            }
            run_message(&job, &outbox, row, observer, labels).await?;
        }
        if rows.len() == 50 && next.is_none() {
            next = Some(Instant::now() + std::time::Duration::from_secs(5));
        }
    }
    Ok(next)
}

async fn run_message(
    job: &JobRule,
    outbox: &Outbox<'_>,
    due: &Document,
    observer: &StatusObserver,
    labels: &Catalog,
) -> Result<()> {
    let key = due.get_str("taskKey").unwrap_or_default();
    if key.is_empty() || !enabled(job).await? {
        return Ok(());
    }
    let db = &job.registry.db;
    let at = iso(OffsetDateTime::now_utc());
    let filter = doc! {"_id":due.get("_id"),"taskKey":key,"baseGroupId":job.group.as_deref(),"status":"scheduled","suspended":{"$ne":true},"dueAtIso":due.get("dueAtIso")};
    let claim = doc! {"status":"running","lastRunAtIso":&at,"updatedDate":&at,"updatedUser":ACTOR};
    let tasks = db.collection::<Document>(TASKS);
    let Some(task) = tasks
        .find_one_and_update(filter, doc! {"$set":claim})
        .return_document(ReturnDocument::After)
        .await?
    else {
        return Ok(());
    };
    let run_id = Uuid::new_v4().to_string();
    begin_run(
        db,
        &run_id,
        key,
        text(&task, "actionKey"),
        &at,
        detail(labels, "started"),
    )
    .await?;
    let result = execute(&task, outbox, labels, &run_id, observer)
        .await
        .unwrap_or_else(|_| TaskResult {
            status: "failed",
            detail: detail(labels, "failed").into(),
            failed: 1,
            ..Default::default()
        });
    let TaskResult {
        status,
        count,
        ref detail,
        next,
        ..
    } = result;
    let now = iso(OffsetDateTime::now_utc());
    let mut filter = doc! {"_id":task.get("_id"),"status":"running"};
    let tracked = task.get_bool("pendingCounterTracked") == Ok(true);
    if tracked {
        filter.insert("pendingCounterTracked", true);
    }
    let mut fields = doc! {"status":status,"pendingCounterTracked":tracked && next.is_some(),"lastRunAtIso":&now,"lastRunStatus":status,"lastRunDetail":&detail,"lastRunCount":count,"updatedDate":&now,"updatedUser":ACTOR};
    if let Some(at) = next {
        fields.insert("dueAtIso", iso(at));
    }
    let saved = tasks.update_one(filter, doc! {"$set":fields}).await?;
    if next.is_none() && saved.matched_count > 0 && tracked {
        adjust_pending_count(
            db,
            job.group.as_deref(),
            &job.key,
            -1,
            "admin.jobs.rule.scheduled.messages",
        )
        .await?;
    }
    finish_run(db, &run_id, &now, &result).await?;
    Ok(())
}

#[derive(Default)]
pub(super) struct TaskResult {
    pub status: &'static str,
    pub detail: String,
    pub count: i32,
    pub notifications: i32,
    pub emails: i32,
    pub failed: i32,
    pub next: Option<OffsetDateTime>,
}

async fn execute(
    task: &Document,
    outbox: &Outbox<'_>,
    labels: &Catalog,
    run_id: &str,
    observer: &StatusObserver,
) -> Result<TaskResult> {
    let empty = Document::new();
    let payload = task.get_document("payload").unwrap_or(&empty);
    match text(task, "actionKey") {
        PREPARE => {
            let count = prepare_snapshot(outbox.db, text(payload, "closedCase"), outbox)
                .await
                .map_err(mongodb::error::Error::custom)?;
            Ok(TaskResult {
                status: "completed",
                detail: detail(labels, "feedback").into(),
                count,
                ..Default::default()
            })
        }
        "user.profile.inactivate-after-inactivity" => {
            let days = ["inactiveDays", "inactive_days"]
                .iter()
                .map(|k| text(payload, k))
                .find(|v| !v.is_empty())
                .and_then(|v| v.parse::<i32>().ok())
                .unwrap_or(30)
                .max(1);
            let outcome = inactivate(
                outbox.db,
                outbox.demo,
                text(task, "userId"),
                days,
                OffsetDateTime::now_utc(),
                observer,
            )
            .await?;
            let detail = detail(labels, outcome.detail_key);
            if let Some(user) = outcome.profile {
                let status = if outcome.next_due.is_some() {
                    "rescheduled"
                } else {
                    outcome.status
                };
                outbox
                    .db
                    .collection::<Document>("scheduledMessageDeliveries")
                    .insert_one(delivery_record(
                        run_id, task, &user, "action", status, detail,
                    ))
                    .await?;
            }
            Ok(TaskResult {
                status: outcome.status,
                detail: detail.into(),
                count: i32::from(outcome.status == "completed"),
                next: outcome.next_due,
                ..Default::default()
            })
        }
        "event.stage.reminder" | "event.definition.changed" => {
            deliver_event(task, payload, outbox, labels, run_id).await
        }
        _ => Ok(TaskResult {
            status: "failed",
            detail: detail(labels, "unknown").into(),
            failed: 1,
            ..Default::default()
        }),
    }
}
pub(super) fn text<'a>(row: &'a Document, key: &str) -> &'a str {
    row.get_str(key).unwrap_or_default().trim()
}
pub(super) fn delivery_record(
    run_id: &str,
    task: &Document,
    user: &Document,
    channel: &str,
    status: &str,
    detail: &str,
) -> Document {
    doc! {"runId":run_id,"ruleKey":text(task,"taskKey"),"userId":text(user,"userId"),"recipientEmail":text(user,"email"),
    "notificationTemplateKey":text(task,"notificationTemplateKey"),"emailTemplateKey":text(task,"emailTemplateKey"),
    "channel":channel,"status":status,"detail":detail,"createdDate":iso(OffsetDateTime::now_utc()),"createdUser":AUDIT}
}

pub(super) async fn begin_run(
    db: &Database,
    run_id: &str,
    key: &str,
    schedule: &str,
    at: &str,
    detail: &str,
) -> Result<()> {
    let runs = db.collection::<Document>(RUNS);
    runs.insert_one(doc!{"runId":&run_id,"ruleKey":key,"scheduleType":schedule,"status":"running","startedAtIso":&at,"affectedCount":0,"notificationCount":0,"emailQueuedCount":0,"failedCount":0,"detail":detail,"createdDate":&at,"createdUser":AUDIT,"updatedDate":&at,"updatedUser":AUDIT}).await?;
    Ok(())
}
pub(super) async fn finish_run(
    db: &Database,
    run_id: &str,
    now: &str,
    result: &TaskResult,
) -> Result<()> {
    let runs = db.collection::<Document>(RUNS);
    let TaskResult {
        status,
        detail,
        count,
        failed,
        notifications,
        emails,
        ..
    } = result;
    runs.update_one(doc!{"runId":&run_id},doc!{"$set":{"finishedAtIso":&now,"status":status,"detail":detail,"affectedCount":count,"notificationCount":notifications,"emailQueuedCount":emails,"failedCount":failed,"updatedDate":now,"updatedUser":AUDIT}}).await?;
    Ok(())
}
