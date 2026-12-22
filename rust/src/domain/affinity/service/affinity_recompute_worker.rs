use super::{
    absolute_affinity::{number, scoring_config_for_key, text},
    affinity_maintenance::Maintenance,
    affinity_recompute_metrics::counters,
    affinity_recompute_task::enqueue_after,
};
use crate::domain::platform::service::{
    job_group_scope::workspace_criteria, model_status_propagation::ModelStatus,
};
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc, oid::ObjectId},
    error::Result,
};
use myscoutee_base::{
    common::{
        changes::{Changes, Subscription},
        distinct_ids, iso, parse_exact_instant,
    },
    domain::{
        accounts::AccountLogin,
        localization::Cache,
        notifications::{
            Outbox,
            service::{
                adjust_pending_count,
                notification_rule_registry::{JobAdmission, JobRule, NotificationRuleRegistry},
            },
        },
    },
};
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use time::OffsetDateTime;
use tokio::time::Instant;

const RULE: &str = "affinity-recompute";
const TASKS: &str = "affinityRecomputeTasks";
const FAILED: &str = "admin.jobs.run.detail.affinity.failed";

fn due_tasks(stamp: &str) -> Document {
    doc! {"$or":[
        {"status":"pending","availableAtIso":{"$lte":stamp}},
        {"status":"running","leaseUntilIso":{"$gt":"","$lte":stamp}}
    ]}
}

pub fn start(
    stream: &Changes,
    registry: Arc<NotificationRuleRegistry>,
    login: Arc<AccountLogin>,
    labels: Cache,
) {
    let enabled =
        |name: &str, value: &str| std::env::var(name).is_ok_and(|s| s.eq_ignore_ascii_case(value));
    if enabled("AFFINITY_RECOMPUTE_ENABLED", "false") {
        return;
    }
    let watch = enabled("AFFINITY_RECOMPUTE_CHANGE_STREAM_ENABLED", "true");
    if watch {
        let (registry, login, labels) = (registry.clone(), login.clone(), labels.clone());
        let changed = Arc::new(AtomicBool::new(false));
        let wake = changed.clone();
        stream.watch(Subscription {
            name: RULE,
            collections: vec![TASKS, "notificationRuleConfigs"],
            fields: vec![
                "availableAtIso",
                "leaseUntilIso",
                "enabled",
                "status",
                "baseGroupId",
            ],
            before_wakeup: Some(Arc::new(move || wake.store(true, Ordering::Release))),
            disconnect: None,
            run: Arc::new(move || {
                let (registry, login, labels) = (registry.clone(), login.clone(), labels.clone());
                let changed = changed.swap(false, Ordering::AcqRel);
                Box::pin(async move { run(&registry, &login, &labels, false, changed).await })
            }),
        });
    }
    if !watch
        || enabled(
            "AFFINITY_RECOMPUTE_CHANGE_STREAM_FALLBACK_POLL_ENABLED",
            "true",
        )
    {
        tokio::spawn(async move {
            let tasks = registry.db.collection::<Document>(TASKS);
            loop {
                tokio::time::sleep(Duration::from_secs(1)).await;
                let due = tasks
                    .find_one(due_tasks(&iso(OffsetDateTime::now_utc())))
                    .projection(doc! {"_id":1})
                    .await;
                if let Ok(Some(_)) = due {
                    let _ = run(&registry, &login, &labels, true, false).await;
                }
            }
        });
    }
}

async fn run(
    registry: &Arc<NotificationRuleRegistry>,
    login: &AccountLogin,
    labels: &Cache,
    scheduled: bool,
    changed: bool,
) -> Result<Option<Instant>> {
    let mut next = None;
    let mut failure = None;
    let catalog = labels
        .resolve("en")
        .await
        .map_err(|e| mongodb::error::Error::custom(e.to_string()))?
        .snapshot();
    let empty = HashMap::new();
    let worker = RecomputeWorker {
        outbox: login.roles(registry.demo).outbox,
        labels: catalog.bundle("en", "", "").data.unwrap_or(&empty),
    };
    for job in registry.configured_groups(RULE).await? {
        match worker.run_group(&job, scheduled, changed).await {
            Ok(Some(at)) if next.is_none_or(|t| at < t) => next = Some(at),
            Err(e) => {
                if !scheduled {
                    counters(registry.demo, job.group.as_deref())
                        .lock()
                        .unwrap()
                        .values
                        .change_stream_errors += 1;
                }
                failure = Some(e);
            }
            _ => {}
        }
    }
    if let Some(e) = failure {
        return Err(e);
    }
    Ok(next)
}

pub struct RecomputeWorker<'a> {
    pub outbox: Outbox<'a>,
    pub labels: &'a HashMap<String, String>,
}

fn debounce(cfg: &Document, kind: &str) -> i32 {
    let (key, seconds) = match kind {
        "USER" => ("userChangedDebounceSeconds", 300.),
        "EVENT" => ("eventChangedDebounceSeconds", 180.),
        "ASSET" => ("assetChangedDebounceSeconds", 180.),
        "CONFIG" => ("configChangedDebounceSeconds", 900.),
        _ => ("", 60.),
    };
    cfg.get_document("jobs")
        .map_or(seconds, |o| number(o, key, seconds))
        .clamp(0., 86400.) as i32
}
impl RecomputeWorker<'_> {
    fn message(&self, key: &str) -> &str {
        self.labels.get(key).map(String::as_str).unwrap_or_default()
    }
    async fn run_group(
        &self,
        job: &JobRule,
        scheduled: bool,
        changed: bool,
    ) -> Result<Option<Instant>> {
        let now = OffsetDateTime::now_utc();
        let group = job.group.as_deref();
        if scheduled && !job.due(now).await? {
            return Ok(None);
        }
        let first = self
            .outbox
            .db
            .collection::<Document>(TASKS)
            // Compare only the earliest pending task and lease in this group.
            .aggregate([
                doc! {"$match":{"baseGroupId":group,"status":"pending"}},
                doc! {"$sort":{"availableAtIso":1}},
                doc! {"$limit":1},
                doc! {"$project":{"availableAtIso":1}},
                doc! {"$unionWith":{"coll":TASKS,"pipeline":[
                    {"$match":{"baseGroupId":group,"status":"running","leaseUntilIso":{"$gt":""}}},
                    {"$sort":{"leaseUntilIso":1}},
                    {"$limit":1},
                    {"$project":{"availableAtIso":"$leaseUntilIso"}}
                ]}},
                doc! {"$sort":{"availableAtIso":1}},
                doc! {"$limit":1},
            ])
            .await?
            .try_next()
            .await?;
        let at = first
            .as_ref()
            .and_then(|r| parse_exact_instant(text(r, "availableAtIso")));
        let mode = if scheduled {
            JobAdmission::Scheduled
        } else {
            counters(self.outbox.demo, group)
                .lock()
                .unwrap()
                .wakeup(at, now, changed);
            JobAdmission::Queued
        };
        if first.is_none() {
            return Ok(None);
        }
        if let Some(at) = at
            && at > now
        {
            return Ok(Some(Instant::now() + (at - now).unsigned_abs()));
        }
        let Some(run) = job
            .begin(
                mode,
                self.message("admin.jobs.run.detail.scheduled.starting"),
                RULE,
                now,
            )
            .await?
        else {
            return Ok(Some(Instant::now() + Duration::from_secs(5)));
        };
        match self.process(group, now, scheduled).await {
            Ok(n) => {
                run.finish(
                    n,
                    "completed",
                    self.message("admin.jobs.run.detail.affinity.completed"),
                )
                .await?;
            }
            Err(e) => {
                run.finish(0, "failed", self.message(FAILED)).await?;
                return Err(e);
            }
        }
        Ok(None)
    }

    pub async fn process(
        &self,
        group: Option<&str>,
        now: OffsetDateTime,
        scheduled: bool,
    ) -> Result<i32> {
        let db = self.outbox.db;
        let meter = counters(self.outbox.demo, group);
        let running = meter.lock().unwrap().running.clone();
        let Ok(_guard) = running.try_lock() else {
            meter.lock().unwrap().values.busy_skips += 1;
            return Ok(0);
        };
        let cfg = scoring_config_for_key(
            db,
            group.unwrap_or("default"),
            doc! {"jobs":1,"absolute":1,"boost":1},
        )
        .await?;
        let empty = Document::new();
        let settings = cfg.get_document("jobs").unwrap_or(&empty);
        let limit = number(settings, "batchSize", 50.).clamp(1., 10000.) as i64;
        let lease = time::Duration::seconds(
            number(settings, "leaseDurationSeconds", 600.).clamp(1., 86400.) as i64,
        );
        let start = Instant::now();
        let stamp = iso(now);
        let tasks = db.collection::<Document>(TASKS);
        let mut filter = due_tasks(&stamp);
        filter.insert("baseGroupId", group);
        let view =
            doc! {"targetType":1,"targetId":1,"availableAtIso":1,"updatedDate":1,"createdDate":1};
        let mut leased: Vec<Document> = tasks
            .find(filter.clone())
            .sort(doc! {"availableAtIso":1})
            .limit(limit)
            .projection(view.clone())
            .await?
            .try_collect()
            .await?;
        let read = start.elapsed();
        let n = leased.len();
        if n == 0 {
            meter
                .lock()
                .unwrap()
                .record(scheduled, read, start.elapsed(), 0, &leased, now);
            return Ok(0);
        }
        let token = format!("affinity-worker-{}", ObjectId::new().to_hex());
        let ids: Vec<_> = leased
            .iter()
            .filter_map(|row| row.get("_id").cloned())
            .collect();
        filter.insert("_id", doc! {"$in":&ids});
        let claim=tasks.update_many(filter,doc!{"$set":{"status":"running","leaseUntilIso":iso(now+lease),"workerId":&token,"updatedDate":&stamp,"updatedUser":&token},"$inc":{"attemptCount":1,"version":1_i64}}).await?;
        if claim.matched_count != n as u64 {
            leased = tasks
                .find(doc! {"_id":{"$in":ids},"workerId":&token})
                .projection(view)
                .await?
                .try_collect()
                .await?;
        }
        let mut order = vec![];
        let mut batches: HashMap<&str, Vec<&Document>> = HashMap::new();
        for row in &leased {
            let kind = text(row, "targetType");
            if !batches.contains_key(kind) {
                order.push(kind);
            }
            batches.entry(kind).or_default().push(row);
        }
        let mut scope = None;
        let mut failure = None;
        for kind in order {
            let batch = &batches[kind];
            let ids = distinct_ids(batch.iter().map(|t| text(t, "targetId")));
            let result = self
                .process_batch(group, &cfg, &mut scope, kind, &ids, &token)
                .await;
            let end = self
                .finish(group, &token, batch, debounce(&cfg, kind), result.is_err())
                .await;
            if let Err(e) = result.and(end) {
                failure = Some(e);
            }
        }
        meter
            .lock()
            .unwrap()
            .record(scheduled, read, start.elapsed(), n, &leased, now);
        if let Some(e) = failure {
            return Err(e);
        }
        Ok(leased.len() as i32)
    }

    async fn process_batch(
        &self,
        group: Option<&str>,
        cfg: &Document,
        scope: &mut Option<Document>,
        kind: &str,
        ids: &[String],
        token: &str,
    ) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let db = self.outbox.db;
        if matches!(kind, "CONFIG" | "EVENT") && scope.is_none() {
            *scope = Some(workspace_criteria(db, group).await?);
        }
        let empty = Document::new();
        let m = Maintenance {
            db,
            cfg,
            scope: scope.as_ref().unwrap_or(&empty),
        };
        let mut events = vec![];
        let mut assets = vec![];
        match kind {
            "USER" => {
                let targets = ModelStatus {
                    outbox: &self.outbox,
                    labels: self.labels,
                }
                .apply(ids)
                .await?;
                if targets.conflict {
                    queue(db, group, cfg, "USER", "ADMIN_STATUS_CHANGED", token, ids).await?;
                }
                m.people(ids, false).await?;
                let mut delays =
                    HashMap::from([(group.unwrap_or("default"), debounce(cfg, "USER"))]);
                for (kind, items) in [("EVENT", &targets.events), ("ASSET", &targets.assets)] {
                    for (id, dep) in items {
                        let owner = dep.group.as_deref();
                        let key = owner.unwrap_or("default");
                        if !delays.contains_key(key) {
                            let other = scoring_config_for_key(db, key, doc! {"jobs":1}).await?;
                            delays.insert(key, debounce(&other, "USER"));
                        }
                        enqueue_after(
                            db,
                            kind,
                            id,
                            &dep.actor,
                            owner,
                            "USER_CHANGED",
                            false,
                            delays[key],
                        )
                        .await?;
                    }
                }
                return Ok(());
            }
            "CONFIG" => {
                let users = m.people(&[], true).await?;
                events = m.events(&[], Some(&users)).await?;
                let owners: Vec<_> = users.keys().cloned().collect();
                assets = m.assets(&owners, Some(&users)).await?;
            }
            "EVENT" => events = m.events(ids, None).await?,
            "ASSET" => assets = m.assets(ids, None).await?,
            _ => {}
        }
        let (ev, asset) = if kind == "CONFIG" {
            ("AFFINITY_CONFIG_CHANGED", "AFFINITY_CONFIG_CHANGED")
        } else {
            ("EVENT_CHANGED", "ASSET_CHANGED")
        };
        queue(db, group, cfg, "EVENT", ev, token, &events).await?;
        queue(db, group, cfg, "ASSET", asset, token, &assets).await
    }

    async fn finish(
        &self,
        group: Option<&str>,
        token: &str,
        tasks: &[&Document],
        seconds: i32,
        failed: bool,
    ) -> Result<()> {
        let ids: Vec<_> = tasks.iter().filter_map(|r| r.get("_id").cloned()).collect();
        let db = self.outbox.db;
        let now = OffsetDateTime::now_utc();
        let at = iso(now);
        let mut pending = doc! {"workerId":null,"leaseUntilIso":null,"updatedDate":&at,"updatedUser":token,"rerunRequested":false};
        let mut q =
            doc! {"_id":{"$in":&ids},"workerId":token,"status":"running","baseGroupId":group};
        let c = db.collection::<Document>(TASKS);
        let mut complete = pending.clone();
        complete.insert("pendingCounterTracked", false);
        if failed {
            complete.extend(doc! {"status":"failed","lastError":self.message(FAILED)});
        } else {
            complete.extend(doc! {"status":"done","completedAtIso":&at});
        }
        q.extend(doc! {"rerunRequested":{"$ne":true},"pendingCounterTracked":true});
        let n = c
            .update_many(q.clone(), doc! {"$set":&complete,"$inc":{"version":1_i64}})
            .await?
            .matched_count;
        let adjust = adjust_pending_count(
            db,
            group,
            RULE,
            -(n as i32),
            "admin.jobs.rule.affinity.recompute",
        )
        .await;
        if n == ids.len() as u64 {
            return adjust;
        }
        // Concurrent changes request a second pass without incrementing the pending counter.
        q.remove("pendingCounterTracked");
        q.remove("rerunRequested");
        pending.extend(doc!{"status":"pending","availableAtIso":iso(now+time::Duration::seconds(i64::from(seconds))),"completedAtIso":null});
        c.update_many(q,vec![doc!{"$replaceWith":{"$mergeObjects":["$$ROOT",{"$cond":["$rerunRequested",{"$literal":pending},{"$literal":complete}]},{"version":{"$add":["$version",1]}}]}}]).await?;
        adjust
    }
}

async fn queue(
    db: &Database,
    group: Option<&str>,
    cfg: &Document,
    kind: &str,
    reason: &str,
    actor: &str,
    targets: &[String],
) -> Result<()> {
    let delay = debounce(
        cfg,
        if reason == "AFFINITY_CONFIG_CHANGED" {
            "CONFIG"
        } else {
            kind
        },
    );
    for id in targets {
        enqueue_after(db, kind, id, actor, group, reason, false, delay).await?;
    }
    Ok(())
}
