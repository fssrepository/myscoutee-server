use super::{
    exchange_rate_source::fetch_exchange_rates, exchange_rate_store::save_observations,
    payment_euro::fill_missing_euro,
};
use mongodb::{
    bson::{Document, doc},
    error::{Error, Result},
};
use myscoutee_base::{
    common::changes::{Changes, Subscription},
    domain::{
        accounts::AccountLogin,
        notifications::{
            Outbox,
            service::notification_rule_registry::{JobAdmission, JobRun, NotificationRuleRegistry},
        },
    },
};
use std::{sync::Arc, time::Duration};
use time::OffsetDateTime;
use tokio::time::Instant;

pub(crate) const RULE: &str = "payment-exchange-rates";

pub fn watch(stream: &Changes, registry: Arc<NotificationRuleRegistry>, login: Arc<AccountLogin>) {
    stream.watch(Subscription {
        name: RULE,
        collections: vec!["notificationRuleConfigs"],
        fields: vec!["enabled", "timing", "scheduleSlots"],
        before_wakeup: None,
        disconnect: None,
        run: Arc::new(move || {
            let registry = registry.clone();
            let login = login.clone();
            Box::pin(async move {
                let outbox = login.roles(registry.demo).outbox;
                let mut failure = None;
                for job in registry.configured_groups(RULE).await? {
                    let scope = Outbox {
                        group: job.group.as_deref(),
                        ..outbox
                    };
                    let result = match job
                        .begin(
                            JobAdmission::Scheduled,
                            "admin.jobs.exchange.refreshing",
                            "exchange-rate-job",
                            OffsetDateTime::now_utc(),
                        )
                        .await
                    {
                        Ok(Some(run)) => refresh_exchange_rates(&scope, &run).await,
                        Ok(None) => fill_missing_euro(&scope, false).await,
                        Err(err) => Err(err),
                    };
                    if let Err(err) = result {
                        failure = Some(err)
                    }
                }
                if let Some(err) = failure {
                    return Err(err);
                }
                Ok(Some(Instant::now() + Duration::from_secs(60)))
            })
        }),
    });
}

pub(crate) async fn refresh_exchange_rates(outbox: &Outbox<'_>, run: &JobRun) -> Result<()> {
    match import_exchange_rates(outbox).await {
        Ok(Some(n)) => {
            run.finish(n, "completed", "admin.jobs.exchange.completed")
                .await?
        }
        Ok(None) => {
            run.finish(0, "skipped", "admin.jobs.exchange.unconfigured")
                .await?
        }
        Err(err) => {
            run.finish(0, "failed", "admin.jobs.exchange.failed")
                .await?;
            return Err(err);
        }
    };
    Ok(())
}

pub(super) async fn import_exchange_rates(outbox: &Outbox<'_>) -> Result<Option<i32>> {
    let config = outbox
        .db
        .collection::<Document>("deploymentConfigurations")
        .find_one(doc! {"_id":"deployment-configuration"})
        .projection(doc! {"payment.exchangeRateUrl":1})
        .await?
        .ok_or_else(|| Error::custom("Missing deployment configuration"))?;
    let raw = config
        .get_document("payment")
        .ok()
        .and_then(|payment| payment.get_str("exchangeRateUrl").ok())
        .unwrap_or_default()
        .trim();
    if raw.is_empty() {
        return Ok(None);
    }
    let rows = fetch_exchange_rates(raw, outbox.demo)
        .await
        .ok_or_else(|| Error::custom("Invalid exchange-rate source"))?;
    let count = rows.len() as i32;
    save_observations(outbox.db, outbox.group, rows).await?;
    fill_missing_euro(outbox, true).await?;
    Ok(Some(count))
}
