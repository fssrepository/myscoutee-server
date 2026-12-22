use crate::{
    common::delivery::{self, DeliveryFailure, Handler, OutboundRetryQueue, OutboundRetryWorker},
    domain::administration::service::admin_telemetry::{
        ProjectionInput, ProjectionSignal, signal_projection_inputs,
    },
};
use mongodb::{
    Database,
    bson::{self, DateTime, Document, doc},
};
use myscoutee_base::{
    common::{
        bootstrap::{Databases, Error, env_or},
        changes::{Changes, Subscription},
        iso,
    },
    domain::notifications::service::notification_rule_registry::{
        JobAdmission, JobRun, NotificationRuleRegistry,
    },
};
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use time::OffsetDateTime;

#[derive(Clone, Copy)]
struct Source {
    producer: &'static str,
    collection: &'static str,
    retries: &'static str,
}

const SOURCES: [Source; 3] = [
    Source {
        producer: "affinity",
        collection: "affinityAdminSignalOutbox",
        retries: "affinityAdminSignalOutboxRetries",
    },
    Source {
        producer: "events",
        collection: "eventAdminSignalOutbox",
        retries: "eventAdminSignalOutboxRetries",
    },
    Source {
        producer: "notifications",
        collection: "notificationAdminSignalOutbox",
        retries: "notificationAdminSignalOutboxRetries",
    },
];

#[derive(Clone)]
enum Target {
    Local,
    #[cfg(feature = "transport")]
    Remote(Arc<myscoutee_base::common::transport::Client>, bool),
}
struct Outbox {
    target: Target,
    source: Source,
    registry: Arc<NotificationRuleRegistry>,
    retry: OutboundRetryQueue,
}

#[derive(serde::Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Revisions {
    derived_revision: i64,
    queues_revision: i64,
    delivered_derived_revision: i64,
    delivered_queues_revision: i64,
}

impl Revisions {
    // Match the Java TreeMap string used to identify a persisted delivery receipt.
    fn pending(&self, producer: &str) -> Option<(String, Document)> {
        let mut payload = Document::new();
        let mut values = Vec::new();
        if self.derived_revision > self.delivered_derived_revision {
            payload.insert("DERIVED", self.derived_revision);
            values.push(format!("DERIVED={}", self.derived_revision));
        }
        if self.queues_revision > self.delivered_queues_revision {
            payload.insert("QUEUES", self.queues_revision);
            values.push(format!("QUEUES={}", self.queues_revision));
        }
        if values.is_empty() {
            return None;
        }
        let key = format!("{}{{{}}}", producer, values.join(", "));
        Some((myscoutee_base::common::receipt_id(&key), payload))
    }
}

pub async fn start(
    db: &Databases,
    registries: &[Arc<NotificationRuleRegistry>],
    worker: &OutboundRetryWorker,
) -> Result<(), Error> {
    start_sources(db, registries, worker, &SOURCES, Target::Local).await
}

#[cfg(feature = "transport")]
pub async fn start_producer(
    db: &Databases,
    registries: &[Arc<NotificationRuleRegistry>],
    producer: &str,
) -> Result<(), Error> {
    let source = SOURCES
        .iter()
        .find(|s| s.producer == producer)
        .ok_or("unknown projection producer")?;
    let client = crate::domain::administration::transport::TELEMETRY.client()?;
    start_sources(
        db,
        registries,
        &OutboundRetryWorker::new()?,
        std::slice::from_ref(source),
        Target::Remote(client, false),
    )
    .await
}

async fn start_sources(
    db: &Databases,
    registries: &[Arc<NotificationRuleRegistry>],
    worker: &OutboundRetryWorker,
    sources: &[Source],
    target: Target,
) -> Result<(), Error> {
    let ms = env_or("ADMIN_STATS_SIGNAL_PUSH_DELAY_MS", "3600000").parse::<u64>()?;
    if ms == 0 {
        return Err("invalid admin statistics delivery delay".into());
    }
    let delay = Duration::from_millis(ms);
    for &source in sources {
        let mut boxes = Vec::new();
        for registry in registries {
            let stream = if registry.demo {
                &db.demo_changes
            } else {
                &db.changes
            };
            let store = registry.db.clone();
            let target = match &target {
                Target::Local => Target::Local,
                #[cfg(feature = "transport")]
                Target::Remote(c, _) => Target::Remote(c.clone(), registry.demo),
            };
            let retry_target = target.clone();
            let retry: Handler = Arc::new(move |task| {
                let store = store.clone();
                let target = retry_target.clone();
                Box::pin(async move { source.deliver(&store, &task.request, &target).await })
            });
            let retry = worker
                .register(
                    stream,
                    registry.clone(),
                    source.retries,
                    "admin-projection-signal",
                    retry,
                    None,
                )
                .await?;
            source.subscribe(stream, &registry.db);
            boxes.push(Outbox {
                target,
                source,
                registry: registry.clone(),
                retry,
            });
        }
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(delay).await;
                for outbox in &boxes {
                    if outbox.flush().await.is_err() {
                        eprintln!("Pending admin statistics delivery for {}", source.producer)
                    }
                }
            }
        });
    }
    Ok(())
}

impl Source {
    fn subscribe(self, stream: &Changes, db: &Database) {
        let watch = |name: &'static str, collections, fields, key: &'static str| {
            let state = db.collection::<Document>(self.collection);
            let mut subscription = Subscription::cache(name, collections, move || {
                let state = state.clone();
                async move {
                    let mut increment = Document::new();
                    increment.insert(key, 1i64);
                    state
                        .update_one(doc! {"_id":"inputs"}, doc! {"$inc":increment})
                        .upsert(true)
                        .await?;
                    Ok(())
                }
            });
            subscription.fields = fields;
            stream.watch(subscription);
        };
        match self.producer {
            "affinity" => {
                watch(
                    "affinity-admin-derived",
                    vec!["userAffinityEdges", "userRates"],
                    vec![],
                    "derivedRevision",
                );
                watch(
                    "affinity-admin-queues",
                    vec!["affinityRecomputeTasks"],
                    vec![],
                    "queuesRevision",
                );
            }
            "events" => watch(
                "events-admin-derived",
                vec!["activityMembers"],
                vec![],
                "derivedRevision",
            ),
            "notifications" => {
                watch(
                    "notifications-admin-queues",
                    vec!["notificationOutbox"],
                    vec![],
                    "queuesRevision",
                );
                watch(
                    "notifications-admin-jobs",
                    vec!["notificationRuleConfigs"],
                    vec!["baseGroupId", "ruleKey", "runState.lastRunStatus"],
                    "queuesRevision",
                );
            }
            _ => unreachable!(),
        }
    }

    async fn deliver(
        self,
        db: &Database,
        payload: &Document,
        target: &Target,
    ) -> Result<(), DeliveryFailure> {
        let revisions: BTreeMap<ProjectionInput, i64> =
            bson::from_document(payload.clone()).map_err(|_| DeliveryFailure::Permanent)?;
        if revisions.is_empty() || revisions.values().any(|revision| *revision < 1) {
            return Err(DeliveryFailure::Permanent);
        }
        let mut receipt = Document::new();
        for (input, revision) in &revisions {
            receipt.insert(
                match input {
                    ProjectionInput::Derived => "deliveredDerivedRevision",
                    ProjectionInput::Queues => "deliveredQueuesRevision",
                },
                *revision,
            );
        }
        let signal = ProjectionSignal {
            producer: self.producer.to_owned(),
            revisions,
        };
        match target {
            Target::Local => signal_projection_inputs(db, &signal).await,
            #[cfg(feature = "transport")]
            Target::Remote(c, demo) => {
                crate::domain::administration::transport::send_signal(c.for_mode(*demo), signal)
                    .await
            }
        }
        .map_err(|_| DeliveryFailure::Temporary)?;
        db.collection::<Document>(self.collection)
            .update_one(doc! {"_id":"inputs"}, doc! {"$max":receipt})
            .await
            .map_err(|_| DeliveryFailure::Temporary)?;
        Ok(())
    }
}

impl Outbox {
    async fn flush(&self) -> Result<(), Error> {
        let source = self.source;
        let Some((id, payload)) = self
            .registry
            .db
            .collection::<Revisions>(source.collection)
            .find_one(doc! {"_id":"inputs"})
            .await?
            .and_then(|state| state.pending(source.producer))
        else {
            return Ok(());
        };
        if self.retry.contains(&id).await? {
            return Ok(());
        }
        let key = format!("{}-admin-signals", source.producer);
        let groups = self.registry.configured_groups(&key).await?;
        let started = OffsetDateTime::now_utc();
        let mut runs: Vec<JobRun> = Vec::new();
        let result: Result<_, Error> = async {
            for group in groups {
                if let Some(run) = group
                    .begin(
                        JobAdmission::Scheduled,
                        "Statistics delivery started.",
                        &key,
                        started,
                    )
                    .await?
                {
                    runs.push(run)
                }
            }
            if runs.is_empty() {
                return Ok((0, "completed", "Statistics delivery skipped."));
            }
            let claims: Vec<_> = runs
                .iter()
                .map(|r| delivery::JobRun {
                    rule_key: key.clone(),
                    group_id: r.job.group.clone(),
                    started_at_iso: Some(iso(r.started)),
                })
                .collect();
            if !self
                .retry
                .start_original(&id, payload.clone(), &claims, DateTime::now())
                .await?
            {
                return Ok((
                    0,
                    "completed",
                    "Statistics delivery already owned by another run.",
                ));
            }
            let failure = match source
                .deliver(&self.registry.db, &payload, &self.target)
                .await
            {
                Err(error) => Some(error),
                Ok(()) => self
                    .retry
                    .original_succeeded(&id, DateTime::now())
                    .await
                    .err()
                    .map(|_| DeliveryFailure::Temporary),
            };
            if let Some(failure) = failure {
                self.retry
                    .failed(&id, payload, &claims, failure, DateTime::now(), 1)
                    .await?;
                return Ok((
                    0,
                    "failed",
                    "Delivery failed; retry worker owns subsequent attempts.",
                ));
            }
            Ok((1, "completed", "Statistics delivered."))
        }
        .await;
        let (count, status, detail) = result.as_ref().copied().unwrap_or((
            0,
            "failed",
            "Statistics delivery could not start.",
        ));
        let mut finished = result.map(|_| ());
        for run in runs {
            if let Err(error) = run.finish(count, status, detail).await {
                finished = Err(error.into());
            }
        }
        finished
    }
}
