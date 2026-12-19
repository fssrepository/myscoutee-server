use crate::domain::platform::service::job_group_scope::{event_job_group, job_group};
use mongodb::{
    Database, IndexModel,
    bson::{Bson, Document, doc},
    error::{ErrorKind, WriteFailure},
    options::IndexOptions,
};
use myscoutee_base::{
    common::{iso, sortable_date},
    domain::notifications::service::adjust_pending_count,
};
use time::{Duration, OffsetDateTime};

pub async fn ensure_indexes(db: &Database) -> mongodb::error::Result<()> {
    db.collection::<Document>("affinityConfigs")
        .create_indexes(
            [
                (
                    "affinity_config_active_version",
                    doc! {"active":1,"version":-1},
                    false,
                ),
                (
                    "affinity_config_key_version",
                    doc! {"key":1,"version":-1},
                    true,
                ),
            ]
            .map(|(name, keys, unique)| {
                IndexModel::builder()
                    .keys(keys)
                    .options(
                        IndexOptions::builder()
                            .name(name.to_owned())
                            .unique(unique)
                            .build(),
                    )
                    .build()
            }),
        )
        .await?;
    let indexes = [
        ("affinity_recompute_task_key", doc! {"taskKey":1}, true),
        (
            "affinity_recompute_group_status_available",
            doc! {"baseGroupId":1,"status":1,"availableAtIso":1},
            false,
        ),
        (
            "affinity_recompute_task_status_available",
            doc! {"status":1,"availableAtIso":1},
            false,
        ),
        (
            "affinity_recompute_task_target_status",
            doc! {"targetType":1,"status":1},
            false,
        ),
    ]
    .map(|(name, keys, unique)| {
        IndexModel::builder()
            .keys(keys)
            .options(
                IndexOptions::builder()
                    .name(name.to_owned())
                    .unique(unique)
                    .build(),
            )
            .build()
    });
    let leases = IndexModel::builder()
        .keys(doc! {"leaseUntilIso":1,"baseGroupId":1})
        .options(
            IndexOptions::builder()
                .name("affinity_recompute_running_lease".to_owned())
                .partial_filter_expression(doc! {"status":"running"})
                .build(),
        )
        .build();
    db.collection::<Document>("affinityRecomputeTasks")
        .create_indexes(indexes.into_iter().chain([leases]))
        .await?;
    Ok(())
}

pub async fn user_changed(db: &Database, u: &Document) -> mongodb::error::Result<()> {
    enqueue_user(db, u, "USER_CHANGED").await
}
pub fn admin_status_changed(
    db: Database,
    u: Document,
) -> futures_util::future::BoxFuture<'static, mongodb::error::Result<()>> {
    Box::pin(async move { enqueue_user(&db, &u, "ADMIN_STATUS_CHANGED").await })
}
async fn enqueue_user(db: &Database, u: &Document, reason: &str) -> mongodb::error::Result<()> {
    let id = u.get_str("userId").unwrap_or_default();
    if id.is_empty() {
        return Ok(());
    }
    let group = job_group(db, u).await?;
    enqueue(
        db,
        Target {
            kind: "USER",
            id,
            actor: id,
            group,
            reason,
            config_delay: 0,
            public: u.get_str("profileStatus") == Ok("public"),
        },
    )
    .await
}

pub async fn event_members_changed(
    db: &Database,
    id: &str,
    actor: &str,
) -> mongodb::error::Result<()> {
    event_recompute(db, id, actor, "EVENT_MEMBERS_CHANGED").await
}
pub async fn event_changed(db: &Database, id: &str, actor: &str) -> mongodb::error::Result<()> {
    event_recompute(db, id, actor, "EVENT_CHANGED").await
}
async fn event_recompute(
    db: &Database,
    id: &str,
    actor: &str,
    reason: &'static str,
) -> mongodb::error::Result<()> {
    if id.is_empty() {
        return Ok(());
    }
    let group = event_job_group(db, id).await?;
    enqueue(
        db,
        Target {
            kind: "EVENT",
            id,
            actor,
            group,
            reason,
            config_delay: 0,
            public: false,
        },
    )
    .await
}

pub async fn asset_requests_changed(
    db: &Database,
    id: &str,
    actor: &str,
) -> mongodb::error::Result<()> {
    if id.is_empty() {
        return Ok(());
    }
    let group = crate::domain::platform::service::job_group_scope::asset_job_group(db, id).await?;
    enqueue(
        db,
        Target {
            kind: "ASSET",
            id,
            actor,
            reason: "ASSET_REQUESTS_CHANGED",
            group,
            config_delay: 0,
            public: false,
        },
    )
    .await
}
pub(super) async fn config_changed(
    db: &Database,
    key: &str,
    group: Option<&str>,
    actor: &str,
    delay: i32,
) -> mongodb::error::Result<()> {
    enqueue(
        db,
        Target {
            kind: "CONFIG",
            id: key,
            group,
            actor,
            reason: "AFFINITY_CONFIG_CHANGED",
            public: false,
            config_delay: delay,
        },
    )
    .await
}
struct Target<'a> {
    config_delay: i32,
    kind: &'a str,
    id: &'a str,
    actor: &'a str,
    group: Option<&'a str>,
    reason: &'a str,
    public: bool,
}

// Keep one task per target. A worker holding a lease keeps it and gets a rerun.
async fn enqueue(db: &Database, target: Target<'_>) -> mongodb::error::Result<()> {
    let config_delay = target.config_delay;
    let reason = target.reason;
    let group = target.group;
    let seconds = if reason == "AFFINITY_CONFIG_CHANGED" {
        config_delay.clamp(0, 86400)
    } else if matches!(
        reason,
        "USER_CHANGED" | "EVENT_CHANGED" | "EVENT_MEMBERS_CHANGED" | "ASSET_REQUESTS_CHANGED"
    ) {
        let setting = if reason == "EVENT_CHANGED" {
            "eventChangedDebounceSeconds"
        } else if reason == "EVENT_MEMBERS_CHANGED" {
            "eventMembersChangedDebounceSeconds"
        } else if reason == "ASSET_REQUESTS_CHANGED" {
            "assetRequestsChangedDebounceSeconds"
        } else {
            "userChangedDebounceSeconds"
        };
        let cfg = db
            .collection::<Document>("affinityConfigs")
            .find_one(doc! {"active":true,"key":group.unwrap_or("default")})
            .projection(doc! {"jobs":1})
            .await?;
        cfg.as_ref()
            .and_then(|d| d.get_document("jobs").ok())
            .and_then(|j| {
                j.get_i32(setting)
                    .ok()
                    .or_else(|| j.get_i64(setting).ok().map(|n| n.clamp(0, 86400) as i32))
            })
            .unwrap_or(
                if reason == "EVENT_CHANGED" || reason == "ASSET_REQUESTS_CHANGED" {
                    180
                } else {
                    300
                },
            )
            .clamp(0, 86400)
    } else {
        60
    };
    enqueue_after(
        db,
        target.kind,
        target.id,
        target.actor,
        group,
        reason,
        target.public,
        seconds,
    )
    .await
}
pub(super) async fn enqueue_after(
    db: &Database,
    kind: &str,
    id: &str,
    actor: &str,
    group: Option<&str>,
    reason: &str,
    public: bool,
    seconds: i32,
) -> mongodb::error::Result<()> {
    let tasks = db.collection::<Document>("affinityRecomputeTasks");
    let key = format!("{kind}:{id}");
    for _ in 0..5 {
        let previous = tasks.find_one(doc! {"taskKey":&key}).await?;
        let empty = Document::new();
        let before = previous.as_ref().unwrap_or(&empty);
        let now = OffsetDateTime::now_utc();
        let at = iso(now);
        let mut due = iso(now + Duration::seconds(i64::from(seconds)));
        let mut reasons = before.get_array("reasons").cloned().unwrap_or_default();
        if !reasons.iter().any(|r| r.as_str() == Some(reason)) {
            reasons.push(Bson::String(reason.into()))
        }
        let running = before.get_str("status") == Ok("running");
        if let Ok(prior) = before.get_str("availableAtIso")
            && (running || before.get_str("status") == Ok("pending"))
            && sortable_date(prior) > sortable_date(&due)
        {
            due = prior.into()
        }
        let mut fields = doc! {"reasons":reasons,"availableAtIso":due,"updatedDate":&at,"updatedUser":actor,"pendingCounterTracked":true,"rerunRequested":running,"lastError":null};
        if !running {
            fields.extend(doc!{"status":"pending","workerId":null,"leaseUntilIso":null,"completedAtIso":null})
        }
        if previous.is_none() {
            fields.extend(doc!{"taskKey":&key,"targetType":kind,"targetId":id,"baseGroupId":group,"createdDate":at,"attemptCount":0,"version":0_i64});
            if let Err(e) = tasks.insert_one(fields).await {
                if matches!(&*e.kind,ErrorKind::Write(WriteFailure::WriteError(err)) if err.code==11000)
                {
                    continue;
                }
                return Err(e);
            }
        } else {
            let updated = tasks
                .update_one(
                    doc! {"_id":before.get("_id"),"version":before.get("version")},
                    doc! {"$set":fields,"$inc":{"version":1i64}},
                )
                .await?;
            if updated.matched_count == 0 {
                continue;
            }
        }
        if before.get_bool("pendingCounterTracked") != Ok(true) {
            adjust_pending_count(
                db,
                group,
                "affinity-recompute",
                1,
                "admin.jobs.rule.affinity.recompute",
            )
            .await?;
            if kind == "EVENT" {
                for rule in [
                    "event-auto-inviter",
                    "event-tournament-review",
                    "event-counter-expiry",
                ] {
                    adjust_pending_count(db, group, rule, 1, "admin.jobs.table.affected").await?;
                }
            }
            if public {
                adjust_pending_count(
                    db,
                    group,
                    "event-random-groups",
                    1,
                    "admin.jobs.table.users",
                )
                .await?
            }
        }
        break;
    }
    Ok(())
}
