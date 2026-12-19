use super::{DeliveryFailure, OutboundRetryQueue, OutboundRetryTask};
use crate::domain::notifications::service::notification_rule_registry::record_retry_outcome;
use futures_util::future::BoxFuture;
use mongodb::{
    IndexModel,
    bson::{DateTime, doc},
    options::IndexOptions,
};
use myscoutee_base::{
    common::{
        bootstrap::{Error, env_or},
        changes::{Changes, Subscription},
    },
    domain::notifications::service::notification_rule_registry::{
        JobRule, NotificationRuleRegistry,
    },
};
use std::{sync::Arc, time::Duration};
use tokio::{sync::Semaphore, time::Instant};

pub type Handler = Arc<
    dyn Fn(Arc<OutboundRetryTask>) -> BoxFuture<'static, Result<(), DeliveryFailure>> + Send + Sync,
>;

pub struct OutboundRetryWorker {
    slots: Arc<Semaphore>,
    delay: i64,
}
struct Operation {
    slots: Arc<Semaphore>,
    queue: OutboundRetryQueue,
    registry: Arc<NotificationRuleRegistry>,
    send: Handler,
    outcome: Option<Handler>,
}

impl OutboundRetryWorker {
    pub fn new() -> Result<Self, Error> {
        let workers = env_or("OUTBOUND_RETRY_MAX_WORKERS", "10").parse()?;
        let delay = env_or("OUTBOUND_RETRY_INITIAL_DELAY_MS", "60000").parse()?;
        if !(1..=10).contains(&workers) || delay <= 0 {
            return Err("invalid retry configuration".into());
        }
        Ok(Self {
            slots: Arc::new(Semaphore::new(workers)),
            delay,
        })
    }
    pub async fn register(
        &self,
        stream: &Changes,
        registry: Arc<NotificationRuleRegistry>,
        collection: &'static str,
        operation: &'static str,
        send: Handler,
        outcome: Option<Handler>,
    ) -> Result<OutboundRetryQueue, Error> {
        let c = registry.db.collection(collection);
        let indexes = [
            (
                "outbound_retry_due",
                doc! {"operation":1,"status":1,"nextAttemptAt":1,"_id":1},
            ),
            (
                "outbound_retry_report_due",
                doc! {"operation":1,"reportAt":1,"_id":1},
            ),
        ]
        .map(|(name, keys)| {
            IndexModel::builder()
                .keys(keys)
                .options(IndexOptions::builder().name(name.to_owned()).build())
                .build()
        });
        c.create_indexes(indexes).await?;
        let queue = OutboundRetryQueue {
            collection: c,
            operation,
            delay: self.delay,
        };
        let handler = Arc::new(Operation {
            slots: self.slots.clone(),
            queue: queue.clone(),
            registry,
            send,
            outcome,
        });
        stream.watch(Subscription {
            name: collection,
            collections: vec![collection],
            fields: vec!["status", "nextAttemptAt", "reportAt"],
            before_wakeup: None,
            disconnect: None,
            run: Arc::new(move || {
                let handler = handler.clone();
                Box::pin(
                    async move { handler.drain().await.map_err(mongodb::error::Error::custom) },
                )
            }),
        });
        Ok(queue)
    }
}
impl Operation {
    async fn drain(self: &Arc<Self>) -> Result<Option<Instant>, Error> {
        // A task only consumes a durable attempt once a worker is available.
        while let Ok(permit) = self.slots.clone().try_acquire_owned() {
            let task = match self.queue.claim(DateTime::now()).await? {
                Some(t) => t,
                None => match self.queue.claim_report(DateTime::now(), None).await? {
                    Some(t) => t,
                    None => break,
                },
            };
            let op = self.clone();
            tokio::spawn(async move {
                let _permit = permit;
                if let Err(e) = op.execute(Arc::new(task)).await {
                    eprintln!("retry {} execution failed: {e}", op.queue.operation)
                }
            });
        }
        Ok(self.queue.next_due().await?.map(|t| {
            Instant::now()
                + Duration::from_millis(
                    t.timestamp_millis()
                        .saturating_sub(DateTime::now().timestamp_millis())
                        .max(1000) as u64,
                )
        }))
    }
    async fn deliver(&self, task: Arc<OutboundRetryTask>) -> Result<(), DeliveryFailure> {
        let mut active = task.jobs.is_empty();
        for job in &task.jobs {
            let rule = JobRule {
                key: job.rule_key.clone(),
                group: job.group_id.clone(),
                registry: self.registry.clone(),
            };
            if rule
                .find()
                .await
                .map_err(|_| DeliveryFailure::Temporary)?
                .is_some_and(|r| r.enabled == Some(true))
            {
                active = true;
                break;
            }
        }
        if !active {
            return Err(DeliveryFailure::Deferred(Duration::from_secs(60)));
        }
        (self.send)(task).await
    }
    async fn report(&self, task: Arc<OutboundRetryTask>) -> Result<(), DeliveryFailure> {
        if let Some(handler) = &self.outcome {
            handler(task.clone()).await?
        }
        let detail = format!(
            "External delivery {}; attempt {}/3.",
            task.status, task.attempt_count
        );
        for job in &task.jobs {
            if let Some(started) = job.started_at_iso.as_deref() {
                let rule = JobRule {
                    key: job.rule_key.clone(),
                    group: job.group_id.clone(),
                    registry: self.registry.clone(),
                };
                record_retry_outcome(&rule, started, task.attempt_count, &task.status, &detail)
                    .await
                    .map_err(|_| DeliveryFailure::Temporary)?;
            }
        }
        Ok(())
    }
    async fn execute(&self, task: Arc<OutboundRetryTask>) -> Result<(), Error> {
        let report = if task.report_claim.is_some() {
            task
        } else {
            let failure = self.deliver(task.clone()).await.err();
            let Some(report) = self.queue.finish(&task, failure).await? else {
                return Ok(());
            };
            Arc::new(report)
        };
        let failure = self.report(report.clone()).await.err();
        self.queue.complete_report(&report, failure).await
    }
}
