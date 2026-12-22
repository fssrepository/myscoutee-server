use super::admin_affinity_graph_layout::rebuild;
use mongodb::error::Result;
use myscoutee_base::domain::{
    localization::Cache,
    notifications::service::notification_rule_registry::{
        JobAdmission, JobRule, NotificationRuleRegistry,
    },
};
use std::{sync::Arc, time::Duration};
use time::OffsetDateTime;
const RULE: &str = "affinity-graph-layout";
pub fn start(registry: Arc<NotificationRuleRegistry>, labels: Cache) {
    let millis = std::env::var("ADMIN_AFFINITY_GRAPH_LAYOUT_WORKER_CHECK_DELAY_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|v| *v > 0)
        .unwrap_or(5000);
    tokio::spawn(async move {
        loop {
            match registry.configured_groups(RULE).await {
                Ok(rules) => {
                    for job in rules {
                        if run(&job, &labels).await.is_err() {
                            eprintln!("Affinity graph layout job failed")
                        }
                    }
                }
                Err(_) => eprintln!("Could not read affinity graph layout rules"),
            }
            tokio::time::sleep(Duration::from_millis(millis)).await;
        }
    });
}
async fn run(job: &JobRule, labels: &Cache) -> Result<()> {
    let catalog = labels
        .resolve("en")
        .await
        .map_err(|e| mongodb::error::Error::custom(e.to_string()))?
        .snapshot();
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
            message("admin.jobs.run.detail.graph.layout.started"),
            RULE,
            OffsetDateTime::now_utc(),
        )
        .await?
    else {
        return Ok(());
    };
    match rebuild(&job.registry.db, job.group.as_deref()).await {
        Ok(m) => {
            let detail = message("admin.jobs.run.detail.graph.layout.completed")
                .replace("{members}", &m.member_count.to_string())
                .replace("{links}", &m.link_count.to_string());
            run.finish(m.link_count, "completed", &detail).await?;
        }
        Err(err) => {
            run.finish(
                0,
                "failed",
                message("admin.jobs.run.detail.graph.layout.failed"),
            )
            .await?;
            return Err(err);
        }
    }
    Ok(())
}
