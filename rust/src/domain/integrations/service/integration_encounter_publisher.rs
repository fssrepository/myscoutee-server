use super::integration_webhook::enqueue_encounters;
use crate::domain::events::service::{
    event_scheduler::run_scheduled_group,
    mingle_encounter::{
        MinglePublication, has_pending_publication, pending_publication, publication_owners,
    },
};
use mongodb::{Database, error::Result};
use myscoutee_base::{
    common::{
        bootstrap::Error,
        changes::{Changes, Subscription},
    },
    domain::notifications::service::notification_rule_registry::NotificationRuleRegistry,
};
use std::{sync::Arc, time::Duration};
use tokio::time::Instant;

pub fn watch(stream: &Changes, registry: Arc<NotificationRuleRegistry>) {
    stream.watch(Subscription {
        name: "mingle-publication",
        collections: vec!["activityMingleSessions"],
        fields: vec!["status", "encountersPublished"],
        before_wakeup: None,
        disconnect: None,
        run: Arc::new(move || {
            let registry = registry.clone();
            Box::pin(async move { publish_pending(&registry).await })
        }),
    });
}

pub async fn publish_pending(registry: &Arc<NotificationRuleRegistry>) -> Result<Option<Instant>> {
    let db = &registry.db;
    if !has_pending_publication(db).await? {
        return Ok(None);
    }
    let mut failure = None;
    for job in registry.configured_groups("integration-encounters").await? {
        let mut rows = match pending_publication(db, job.group.as_deref()).await {
            Ok(p) if p.is_empty() => continue,
            Ok(p) => p,
            Err(e) => {
                failure = Some(e);
                continue;
            }
        };
        if let Err(err) = run_scheduled_group(&job, "Unable to publish encounters.", async {
            publication_owners(db, &mut rows).await?;
            for row in rows {
                if publish(db, &row).await.is_err() {
                    eprintln!("Mingle publication pending for {:?}", row.event_id)
                }
            }
            Ok(())
        })
        .await
        {
            failure = Some(err)
        }
    }
    if let Some(err) = failure {
        return Err(err);
    }
    Ok(has_pending_publication(db)
        .await?
        .then(|| Instant::now() + Duration::from_secs(5)))
}

async fn publish(db: &Database, row: &MinglePublication) -> std::result::Result<(), Error> {
    if let Some(owner) = row.owner.as_deref() {
        enqueue_encounters(db, owner, &row.event_id).await?;
    }
    row.acknowledge(db).await?;
    Ok(())
}
