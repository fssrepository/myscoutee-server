use super::{
    community_case_counter_work::{TASKS, text},
    community_case_save::Change,
    community_scheduled_tasks::{LEAD, create_due, schedule_filter, task_order},
};
use crate::domain::groups::api::base_groups::BASE_IDS;
use mongodb::{
    Database,
    bson::{Document, doc},
    error::{Error, Result},
};
use myscoutee_base::{
    common::{
        changes::{Changes, Subscription},
        parse_exact_instant,
    },
    domain::notifications::service::notification_rule_registry::{
        JobAdmission, NotificationRuleRegistry,
    },
};
use std::{sync::Arc, time::Duration};
use time::OffsetDateTime;
use tokio::time::Instant;

pub const RULE: &str = "community-scheduled-cases";

pub fn watch<F>(
    stream: &Changes,
    registry: Arc<NotificationRuleRegistry>,
    notify: impl Fn(Change) -> F + Send + Sync + Clone + 'static,
) where
    F: Future<Output = Result<()>> + Send + 'static,
{
    stream.watch(Subscription {
        name: RULE,
        collections: vec![TASKS],
        fields: vec!["baseGroupId", "enabled", "deleted", "nextDueAtIso"],
        before_wakeup: None,
        disconnect: None,
        run: Arc::new(move || {
            let registry = registry.clone();
            let notify = notify.clone();
            Box::pin(async move { run(&registry, notify).await })
        }),
    });
}
async fn next_wakeup(db: &Database) -> Result<Option<Instant>> {
    let row = db
        .collection::<Document>(TASKS)
        .find_one(schedule_filter(doc! {"$ne":null}))
        .sort(task_order())
        .projection(doc! {"nextDueAtIso":1})
        .await?;
    let Some(row) = row else { return Ok(None) };
    let at = parse_exact_instant(text(&row, "nextDueAtIso"))
        .ok_or_else(|| Error::custom("invalid scheduled case date"))?;
    let delay = (at - LEAD - OffsetDateTime::now_utc())
        .try_into()
        .unwrap_or(Duration::ZERO);
    Ok(Some(Instant::now() + delay.max(Duration::from_secs(60))))
}
pub async fn run<F>(
    registry: &Arc<NotificationRuleRegistry>,
    notify: impl Fn(Change) -> F,
) -> Result<Option<Instant>>
where
    F: Future<Output = Result<()>>,
{
    if next_wakeup(&registry.db).await?.is_none() {
        return Ok(None);
    }
    for job in registry.configured_groups(RULE).await? {
        if job.group.as_deref() != Some(BASE_IDS[1]) {
            continue;
        }
        let now = OffsetDateTime::now_utc();
        let Some(run) = job
            .begin(
                JobAdmission::Scheduled,
                "Creating scheduled cases.",
                RULE,
                now,
            )
            .await?
        else {
            continue;
        };
        match create_due(&registry.db, now, &notify).await {
            Ok(n) => {
                run.finish(n, "completed", "Scheduled cases processed.")
                    .await?;
            }
            Err(err) => {
                run.finish(0, "failed", "Unable to create scheduled cases.")
                    .await?;
                return Err(err);
            }
        }
    }
    next_wakeup(&registry.db).await
}
