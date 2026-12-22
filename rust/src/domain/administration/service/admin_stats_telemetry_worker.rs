use super::admin_telemetry_batch::{apply, initial_offset};
use myscoutee_base::{
    common::{
        bootstrap::Error,
        changes::{Changes, Subscription},
        redis::{Client, StreamRecord},
    },
    domain::{
        administration::Stats,
        localization::Cache,
        notifications::service::notification_rule_registry::{
            JobAdmission, JobRule, NotificationRuleRegistry,
        },
    },
};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use time::{Date, OffsetDateTime};
use tokio::time::{Instant, sleep, sleep_until};

const RULE: &str = "admin-telemetry";
#[derive(Default)]
struct Cursor {
    offset: String,
    pending: Vec<StreamRecord>,
    derived: u64,
    queues: u64,
    day: Option<Date>,
}
struct Worker {
    registry: Arc<NotificationRuleRegistry>,
    labels: Cache,
    client: Client,
    settings: &'static Stats,
    derived: Arc<AtomicU64>,
    queues: Arc<AtomicU64>,
    cursors: HashMap<String, Cursor>,
}
pub fn start(
    stream: &Changes,
    registry: Arc<NotificationRuleRegistry>,
    labels: Cache,
    client: Client,
) {
    let settings = Stats::telemetry_settings();
    if !settings.enabled {
        return;
    }
    let worker = Worker {
        registry,
        labels,
        client,
        settings,
        derived: Arc::default(),
        queues: Arc::default(),
        cursors: HashMap::new(),
    };
    let watch = |name, collections, fields, revision: &Arc<AtomicU64>| {
        let counter = revision.clone();
        let dirty = Arc::new(move || {
            counter.fetch_add(1, Ordering::Relaxed);
        });
        stream.watch(Subscription {
            name,
            collections,
            fields,
            before_wakeup: Some(dirty.clone()),
            disconnect: Some(dirty),
            run: Arc::new(|| Box::pin(async { Ok(None) })),
        });
    };
    // Other domains send their revisions through adminWorkerSignals.
    watch("admin-stat-inputs", vec!["users"], vec![], &worker.derived);
    watch(
        "admin-derived-signals",
        vec!["adminWorkerSignals"],
        vec!["derivedRevision"],
        &worker.derived,
    );
    watch(
        "admin-queue-inputs",
        vec!["adminWorkerSignals"],
        vec!["queuesRevision"],
        &worker.queues,
    );
    let millis = std::env::var("ADMIN_STATS_TELEMETRY_WINDOW_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|v| *v > 0)
        .unwrap_or(60000);
    tokio::spawn(worker.run(Duration::from_millis(millis)));
}
impl Worker {
    async fn run(mut self, window: Duration) {
        let mut reader = None;
        let mut unavailable = false;
        loop {
            let result = self.drain().await;
            if let Err(err) = &result
                && !unavailable
            {
                eprintln!("Admin telemetry pass failed, retrying: {err}");
            }
            unavailable = result.is_err();
            let deadline = Instant::now() + window;
            loop {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    break;
                }
                let offsets: BTreeMap<_, _> = self
                    .cursors
                    .iter()
                    .filter(|(_, c)| c.pending.is_empty())
                    .map(|(key, c)| (key.clone(), c.offset.clone()))
                    .collect();
                if offsets.is_empty() || remaining.as_millis() == 0 {
                    sleep_until(deadline).await;
                    break;
                }
                let result: Result<_, Error> = async {
                    if reader.is_none() {
                        reader = Some(self.client.payload_reader().await?);
                    }
                    reader
                        .as_mut()
                        .unwrap()
                        .read(
                            &offsets,
                            self.settings.max_batch_size,
                            remaining.min(Duration::from_secs(30)),
                        )
                        .await
                }
                .await;
                match result {
                    Ok(batches) => {
                        for (key, batch) in batches {
                            if let Some(c) = self.cursors.get_mut(&key) {
                                c.pending = batch;
                            }
                        }
                    }
                    Err(_) => {
                        if !unavailable {
                            eprintln!("Admin telemetry Redis reader unavailable, retrying")
                        }
                        unavailable = true;
                        reader = None;
                        sleep(
                            deadline
                                .saturating_duration_since(Instant::now())
                                .min(Duration::from_secs(5)),
                        )
                        .await;
                    }
                }
            }
        }
    }
    async fn drain(&mut self) -> Result<(), Error> {
        let rules = self.registry.configured_groups(RULE).await?;
        let mut active = HashSet::with_capacity(rules.len());
        let mut result = Ok(());
        for job in rules {
            let key = self.settings.key(self.registry.demo, job.group.as_deref());
            if let Err(err) = self.pass(&job, &key).await {
                result = Err(err)
            }
            active.insert(key);
        }
        self.cursors.retain(|key, _| active.contains(key));
        result
    }
    async fn pass(&mut self, job: &JobRule, key: &str) -> Result<(), Error> {
        let group = job.group.as_deref();
        let c = self.cursors.entry(key.to_owned()).or_default();
        if c.offset.is_empty() {
            c.offset = initial_offset(&self.registry.db, group.unwrap_or("global")).await?;
        }
        // Capture before reading so a concurrent write leaves work for the next window.
        let derived = self.derived.load(Ordering::Relaxed);
        let queues = self.queues.load(Ordering::Relaxed);
        let now = OffsetDateTime::now_utc();
        let day = Some(now.date());
        let refresh = c.day != day || c.derived != derived;
        if !refresh && c.queues == queues && c.pending.is_empty() {
            return Ok(());
        }
        let catalog = self.labels.resolve("en").await?.snapshot();
        let labels = catalog.bundle("en", "", "").data;
        let message = |key: &str| {
            labels
                .and_then(|m| m.get(key))
                .map(String::as_str)
                .unwrap_or_default()
        };
        let Some(run) = job
            .begin(
                JobAdmission::Scheduled,
                message("admin.jobs.run.detail.scheduled.started"),
                RULE,
                now,
            )
            .await?
        else {
            return Ok(());
        };
        let result: Result<(), Error> = async {
            apply(
                &self.registry.db,
                group,
                &c.pending,
                refresh,
                message("stats.segment.community"),
            )
            .await?;
            if !c.pending.is_empty() {
                let ids: Vec<_> = c.pending.iter().map(|r| r.id.clone()).collect();
                self.client.delete_records(key, &ids).await?;
                c.offset = ids.last().unwrap().clone();
                c.pending.clear();
            }
            Ok(())
        }
        .await;
        if let Err(err) = result {
            run.finish(
                0,
                "failed",
                message("admin.jobs.run.detail.telemetry.failed"),
            )
            .await?;
            return Err(err);
        }
        c.day = day;
        c.derived = derived;
        c.queues = queues;
        run.finish(
            0,
            "completed",
            message("admin.jobs.run.detail.scheduled.completed"),
        )
        .await?;
        Ok(())
    }
}
