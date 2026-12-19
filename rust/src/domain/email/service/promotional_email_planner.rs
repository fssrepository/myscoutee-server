use super::{
    promotional_email_rule_evaluator::{campaign_variables, qualifies},
    scheduled_message_worker::{TaskResult, begin_run, delivery_record, detail, finish_run, text},
    scheduled_notification_delivery::{
        enabled_template, message_branding, send_notification, template_email,
    },
};
use crate::domain::{
    events::service::activities_members::notification_audience,
    platform::service::{
        country_partition::supported_countries, job_group_scope::workspace_criteria,
    },
};
use chrono::{DateTime, Utc};
use croner::parser::{CronParser, Seconds, Year};
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
    error::Result,
};
use myscoutee_base::{
    common::{bootstrap::env_or, changes::Changes, iso, parse_instant},
    domain::{
        accounts::{AccountLogin, count},
        localization::{Cache, Catalog},
        notifications::{
            Outbox,
            service::notification_rule_registry::{
                JobAdmission, JobRule, NotificationRuleRegistry,
            },
        },
    },
};
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};
use time::{Duration, OffsetDateTime};

use uuid::Uuid;

const RULE: &str = "promotional-email-planning";
const ACTOR: &str = "email-planner";
const CAMPAIGNS: &str = "emailCampaignRules";
fn delay(key: &str, default: i64) -> Duration {
    Duration::milliseconds(
        std::env::var(key)
            .ok()
            .and_then(|v| v.parse::<i64>().ok())
            .filter(|v| *v > 0 && *v <= i64::MAX / 1_000_000)
            .unwrap_or(default),
    )
}
fn schedule(rule: &Document) -> &'static str {
    match text(rule, "scheduleType").to_ascii_lowercase().as_str() {
        "one_time" | "one-time" | "once" => "one_time",
        "cron" => "cron",
        _ if !text(rule, "cronExpression").is_empty() => "cron",
        _ => "",
    }
}
fn next_run(rule: &Document, after: OffsetDateTime) -> Option<OffsetDateTime> {
    match schedule(rule) {
        "one_time" => None,
        "cron" => {
            let expr = text(rule, "cronExpression");
            let zone = text(rule, "timezone");
            let zone = if zone.is_empty() {
                chrono_tz::UTC
            } else {
                zone.parse::<chrono_tz::Tz>().ok()?
            };
            let cron = CronParser::builder()
                .seconds(Seconds::Required)
                .year(Year::Disallowed)
                .dom_and_dow(true)
                .build()
                .parse(expr)
                .ok()?;
            let local =
                DateTime::<Utc>::from_timestamp(after.unix_timestamp(), after.nanosecond())?
                    .with_timezone(&zone);
            let next = cron.find_next_occurrence(&local, false).ok()?;
            OffsetDateTime::from_unix_timestamp(next.timestamp()).ok()
        }
        _ => after.checked_add(
            delay("EMAIL_PROMOTIONS_PLANNING_DELAY_MS", 3600000).max(Duration::minutes(1)),
        ),
    }
}
fn due(rule: &Document, now: OffsetDateTime) -> bool {
    if rule.get_bool("enabled") != Ok(true)
        || rule.get_bool("suspended") == Ok(true)
        || text(rule, "ruleKey").is_empty()
    {
        return false;
    }
    let last = parse_instant(text(rule, "lastRunAtIso"));
    let kind = schedule(rule);
    if kind == "one_time" {
        return last.is_none()
            && parse_instant(text(rule, "oneTimeAtIso")).is_some_and(|t| t <= now);
    }
    if let Some(at) = parse_instant(text(rule, "nextRunAtIso")) {
        return at <= now;
    }
    if last.is_none() && kind != "cron" {
        return true;
    }
    let base = last
        .or_else(|| parse_instant(text(rule, "createdDate")))
        .unwrap_or(now);
    next_run(rule, base).is_some_and(|t| t <= now)
}

pub fn watch(
    stream: &Changes,
    registry: Arc<NotificationRuleRegistry>,
    login: Arc<AccountLogin>,
    labels: Cache,
) {
    if !env_or("EMAIL_ENABLED", "false").eq_ignore_ascii_case("true")
        || env_or("EMAIL_PROMOTIONS_ENABLED", "true").eq_ignore_ascii_case("false")
    {
        return;
    }
    let interval = delay("EMAIL_PROMOTIONS_SCHEDULER_POLL_DELAY_MS", 60000).unsigned_abs();
    let db = registry.db.clone();
    let revision = Arc::new(AtomicU64::new(0));
    let changed = revision.clone();
    let present = stream.watch_presence("email-campaign-presence", vec![CAMPAIGNS], move || {
        changed.fetch_add(1, Ordering::Relaxed);
        let db = db.clone();
        async move {
            Ok(db
                .collection::<Document>(CAMPAIGNS)
                .find_one(doc! {"enabled":true})
                .projection(doc! {"_id":1})
                .await?
                .is_some())
        }
    });
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(interval).await;
            if present()
                && run(
                    &registry,
                    login.roles(registry.demo).outbox,
                    &labels.snapshot(),
                    &revision,
                )
                .await
                .is_err()
            {
                eprintln!("Email campaign planning failed")
            }
        }
    });
}

async fn run(
    registry: &Arc<NotificationRuleRegistry>,
    outbox: Outbox<'_>,
    labels: &Catalog,
    revision: &AtomicU64,
) -> Result<()> {
    let mut failure = None;
    for job in registry.configured_groups(RULE).await? {
        let now = OffsetDateTime::now_utc();
        let Some(run) = job
            .begin(
                JobAdmission::Scheduled,
                labels
                    .message("en", "admin.jobs.run.detail.scheduled.started")
                    .unwrap_or_default(),
                RULE,
                now,
            )
            .await?
        else {
            continue;
        };
        let box_for_group = Outbox {
            group: job.group.as_deref(),
            ..outbox
        };
        let work:Result<()>=async{
 let mut rules=registry.db.collection::<Document>(CAMPAIGNS).find(doc!{"baseGroupId":job.group.as_deref(),"enabled":true,"suspended":{"$ne":true}}).sort(doc!{"priority":-1,"ruleKey":1}).await?;
 let mut error=None;
 while let Some(rule)=rules.try_next().await?{
 if due(&rule,now)&&let Err(e)=run_campaign(&job,&rule,labels,&box_for_group,revision).await{error=Some(e);}
 }
 error.map_or(Ok(()),Err)
 }.await;
        if let Err(e) = work {
            failure = Some(e);
            run.finish(0, "failed", detail(labels, "failed")).await?;
        } else {
            run.finish(
                0,
                "completed",
                labels
                    .message("en", "admin.jobs.run.detail.scheduled.completed")
                    .unwrap_or_default(),
            )
            .await?;
        }
    }
    failure.map_or(Ok(()), Err)
}

async fn run_campaign(
    job: &JobRule,
    rule: &Document,
    labels: &Catalog,
    outbox: &Outbox<'_>,
    revision: &AtomicU64,
) -> Result<()> {
    let db = outbox.db;
    let key = text(rule, "ruleKey");
    let at = iso(OffsetDateTime::now_utc());
    let filter = doc! {"baseGroupId":job.group.as_deref(),"ruleKey":key,"enabled":true,"suspended":{"$ne":true},"lastRunAtIso":rule.get("lastRunAtIso")};
    let start = doc! {"running":true,"lastRunStatus":"running","lastRunDetail":detail(labels,"campaign.running"),"updatedUser":ACTOR,"updatedDate":&at};
    let rules = db.collection::<Document>(CAMPAIGNS);
    if rules
        .update_one(filter, doc! {"$set":start})
        .await?
        .matched_count
        == 0
    {
        return Ok(());
    }
    let run_id = Uuid::new_v4().to_string();
    begin_run(
        db,
        &run_id,
        key,
        text(rule, "scheduleType"),
        &at,
        detail(labels, "campaign.started"),
    )
    .await?;
    let (result, error) = match plan_rule(job, rule, labels, outbox, &run_id, revision).await {
        Ok(r) => (r, None),
        Err(e) => (
            TaskResult {
                status: "failed",
                detail: detail(labels, "failed").into(),
                ..Default::default()
            },
            Some(e),
        ),
    };
    let now = OffsetDateTime::now_utc();
    let stamp = iso(now);
    let audit = finish_run(db, &run_id, &stamp, &result).await;
    let next = next_run(rule, now).map(iso).unwrap_or_default();
    let fields = doc! {"running":false,"lastRunAtIso":&stamp,"nextRunAtIso":next,"lastRunStatus":result.status,"lastRunDetail":result.detail,"lastRunCount":result.count,"updatedDate":stamp,"updatedUser":ACTOR};
    rules.update_one(doc!{"baseGroupId":job.group.as_deref(),"ruleKey":key,"running":true,"lastRunAtIso":rule.get("lastRunAtIso")},doc!{"$set":fields}).await?;
    audit?;
    error.map_or(Ok(()), Err)
}

// Fetch delivery limits in one grouped query per recipient batch.
async fn exclusions(
    db: &Database,
    rule: &Document,
    ids: &[&str],
    now: OffsetDateTime,
) -> Result<HashSet<String>> {
    let limit = count(rule, "maxDeliveriesPerUser");
    let hours = count(rule, "cooldownHours");
    let mut skip = HashSet::new();
    if ids.is_empty() || limit == 0 && hours == 0 {
        return Ok(skip);
    }
    let filter = doc! {"ruleKey":rule.get("ruleKey"),"userId":{"$in":ids.to_vec()},"status":{"$ne":"FAILED"}};
    let group = doc! {"_id":"$userId","last":{"$max":"$createdDate"},"sent":{"$sum":{"$cond":[{"$eq":["$status","SENT"]},1,0]}}};
    let mut rows = db
        .collection::<Document>("emailOutbox")
        .aggregate([doc! {"$match":filter}, doc! {"$group":group}])
        .await?;
    while let Some(row) = rows.try_next().await? {
        if (limit > 0 && count(&row, "sent") >= limit)
            || (hours > 0
                && parse_instant(text(&row, "last"))
                    .is_some_and(|t| now - t < Duration::hours(hours)))
        {
            skip.insert(text(&row, "_id").into());
        }
    }
    Ok(skip)
}

fn summary(mut result: TaskResult, labels: &Catalog) -> TaskResult {
    result.count = result.notifications + result.emails;
    result.detail = detail(labels, "campaign.summary")
        .replace("{sent}", &result.notifications.to_string())
        .replace("{queued}", &result.emails.to_string())
        .replace("{skipped}", &result.failed.to_string());
    result
}
async fn plan_rule(
    job: &JobRule,
    rule: &Document,
    labels: &Catalog,
    outbox: &Outbox<'_>,
    run_id: &str,
    revision: &AtomicU64,
) -> Result<TaskResult> {
    let mut result = TaskResult {
        status: "completed",
        ..Default::default()
    };
    let db = outbox.db;
    let notification = enabled_template(
        db,
        rule,
        "notificationTemplates",
        text(rule, "notificationTemplateKey"),
    )
    .await?;
    let letter = enabled_template(db, rule, "emailTemplates", text(rule, "templateKey")).await?;
    if notification.is_none() && letter.is_none() {
        return Ok(summary(result, labels));
    }
    let mut filter = doc! {"workspaceGroupId":workspace_criteria(db,job.group.as_deref()).await?};
    let event = text(rule, "eventId");
    if !event.is_empty() {
        let scope = match text(rule, "audienceScope").to_ascii_lowercase().as_str() {
            "accepted" => "accepted",
            "pending" => "pending",
            _ => "participants",
        };
        let ids = notification_audience(db, event, scope).await?;
        if ids.is_empty() {
            return Ok(summary(result, labels));
        }
        filter.insert("userId", doc! {"$in":ids});
    }
    let (branding, base) = message_branding(db).await?;
    let countries = supported_countries(db)
        .await?
        .into_iter()
        .map(|d| {
            (
                text(&d, "countryCode").to_owned(),
                text(&d, "countryName").to_owned(),
            )
        })
        .collect::<HashMap<_, _>>();
    let mut projection = doc! {"userId":1,"email":1,"name":1,"city":1,"status":1,"profileStatus":1,"partitionKey":1,"completion":1,"activities.events":1,"activities.hosting":1};
    if rule.get_bool("requireMissingRegisteredDevice") == Ok(true)
        || ["minInactiveDays", "maxInactiveDays"]
            .iter()
            .any(|k| rule.get(*k).is_some_and(|v| v != &Bson::Null))
    {
        projection.insert("devices", 1);
    }
    let mut cursor = db
        .collection::<Document>("users")
        .find(filter)
        .projection(projection)
        .batch_size(200)
        .await?;
    let now = OffsetDateTime::now_utc();
    let stamp = iso(now);
    let key = text(rule, "ruleKey");
    let task = doc! {"baseGroupId":job.group.as_deref(),"taskKey":key,"notificationTemplateKey":rule.get("notificationTemplateKey"),"emailTemplateKey":rule.get("templateKey")};
    loop {
        let mut users = Vec::new();
        let mut done = false;
        for _ in 0..200 {
            let Some(user) = cursor.try_next().await? else {
                done = true;
                break;
            };
            if !text(&user, "userId").is_empty() && qualifies(&user, rule, now) {
                users.push(user);
            }
        }
        if users.is_empty() && done {
            break;
        }
        let active = || async {
            Ok::<_,mongodb::error::Error>(db.collection::<Document>(CAMPAIGNS)
          .find_one(doc! {"baseGroupId":job.group.as_deref(),"ruleKey":key,"enabled":true,"suspended":{"$ne":true}}).projection(doc!{"_id":1}).await?.is_some())
        };
        let suspended = || TaskResult {
            status: "suspended",
            detail: detail(labels, "campaign.suspended").into(),
            ..Default::default()
        };
        let mut seen = revision.load(Ordering::Relaxed);
        let mut running = active().await?;
        if !running {
            return Ok(suspended());
        }
        let mut audits = Vec::new();
        let mut letters = Vec::new();
        let mut fallback = Vec::new();
        for user in users {
            let current = revision.load(Ordering::Relaxed);
            if current != seen {
                seen = current;
                running = active().await?;
                if !running {
                    break;
                }
            }
            let vars = campaign_variables(rule, &user, &base, &countries, &branding, labels);
            if let Some(template) = &notification
                && send_notification(outbox, &user, template, &vars, key, &base).await?
            {
                result.notifications += 1;
                audits.push(delivery_record(
                    run_id,
                    &task,
                    &user,
                    "notification",
                    "sent",
                    detail(labels, "campaign.sent"),
                ));
            } else if letter.is_none() || text(&user, "email").is_empty() {
                result.failed += 1;
                audits.push(delivery_record(
                    run_id,
                    &task,
                    &user,
                    "none",
                    "skipped",
                    detail(labels, "campaign.skipped"),
                ));
            } else {
                fallback.push((user, vars));
            }
        }
        let notified = audits.len();
        if running && let Some(template) = &letter {
            let ids: Vec<_> = fallback.iter().map(|(u, _)| text(u, "userId")).collect();
            let excluded = exclusions(db, rule, &ids, now).await?;
            for (user, vars) in fallback {
                if excluded.contains(text(&user, "userId")) {
                    continue;
                }
                if let Some(item) =
                    template_email(&task, &user, template, vars, &stamp, "promotional", ACTOR)
                {
                    letters.push(item);
                    result.emails += 1;
                    audits.push(delivery_record(
                        run_id,
                        &task,
                        &user,
                        "email",
                        "queued",
                        detail(labels, "queued"),
                    ));
                } else {
                    result.failed += 1;
                    audits.push(delivery_record(
                        run_id,
                        &task,
                        &user,
                        "email",
                        "failed",
                        detail(labels, "empty"),
                    ));
                }
            }
        }
        if running && revision.load(Ordering::Relaxed) != seen {
            running = active().await?;
        }
        if !running {
            audits.truncate(notified);
        }
        if !audits.is_empty() {
            db.collection::<Document>("scheduledMessageDeliveries")
                .insert_many(audits)
                .await?;
        }
        if !running {
            return Ok(suspended());
        }
        if !letters.is_empty() {
            db.collection::<Document>("emailOutbox")
                .insert_many(letters)
                .await?;
        }
        if done {
            break;
        }
    }
    Ok(summary(result, labels))
}

#[test]
fn spring_campaign_calendar() {
    let start = parse_instant("2025-02-01T00:00:00Z").unwrap();
    for (days, day) in [
        ("L * *", 28),
        ("LW * *", 28),
        ("1W * *", 3),
        ("* * MON#2", 10),
        ("* * 7", 2),
        ("10 * MON", 10),
        ("* * 5L", 28),
    ] {
        let rule = doc! {"cronExpression":format!("0 0 9 {days}")};
        assert_eq!(
            next_run(&rule, start),
            parse_instant(&format!("2025-02-{day:02}T09:00:00Z")),
            "{days}"
        );
    }
}
