use super::admin_telemetry_projection::MonitoringSnapshot;
use crate::domain::accounts::repository::profile_statistics;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
    error::Result,
};
use std::collections::HashMap;
fn failed(s: &str) -> bool {
    let s = s.to_lowercase();
    ["failed", "error", "missed", "timeout"]
        .iter()
        .any(|k| s.contains(k))
}
impl MonitoringSnapshot {
    pub(super) async fn refresh_queues(
        &mut self,
        db: &Database,
        group: Option<&str>,
    ) -> Result<bool> {
        let mut rules = db
            .collection::<Document>("notificationRuleConfigs")
            .find(doc! {"baseGroupId":group})
            .projection(doc! {"_id":0,"runState.currentStatus":1,"runState.lastRunStatus":1})
            .await?;
        let mut failures = 0i64;
        while let Some(rule) = rules.try_next().await? {
            if let Ok(state) = rule.get_document("runState")
                && ["currentStatus", "lastRunStatus"]
                    .iter()
                    .any(|k| failed(state.get_str(k).unwrap_or_default()))
            {
                failures += 1
            }
        }
        let mut next = HashMap::<String, i64>::from([("queues.rules.failed".into(), failures)]);
        for (name, prefix, statuses) in [
            (
                "affinityRecomputeTasks",
                "queues.recompute.",
                vec!["pending", "running", "failed"],
            ),
            (
                "notificationOutbox",
                "queues.outbox.",
                vec!["pending", "running", "failed", "sent"],
            ),
        ] {
            for status in &statuses {
                next.insert(format!("{prefix}{status}"), 0);
            }
            let mut cursor = db
                .collection::<Document>(name)
                .aggregate([
                    doc! {"$match":{"baseGroupId":group,"status":{"$in":statuses}}},
                    doc! {"$group":{"_id":"$status","n":{"$sum":1}}},
                ])
                .await?;
            while let Some(row) = cursor.try_next().await? {
                let status = row.get_str("_id").unwrap_or_default();
                let n = row
                    .get_i64("n")
                    .unwrap_or_else(|_| row.get_i32("n").unwrap_or_default() as i64);
                next.insert(format!("{prefix}{status}"), n);
            }
        }
        let changed = next
            .iter()
            .any(|(k, n)| self.node_counters.get(k) != Some(n));
        if changed {
            self.node_counters.extend(next)
        }
        Ok(changed)
    }
    pub(super) async fn sync_profiles(&self, db: &Database, group: Option<&str>) -> Result<()> {
        let count = |key: &str| self.node_counters.get(key).copied().unwrap_or_default();
        let metrics = count("queues.recompute.failed")
            + count("queues.outbox.failed")
            + self
                .counters
                .iter()
                .filter(|(k, _)| failed(k))
                .map(|(_, n)| (*n).max(0))
                .sum::<i64>();
        profile_statistics::refresh_admin_profiles(
            db,
            group,
            count("queues.rules.failed").min(i32::MAX as i64) as i32,
            metrics.min(i32::MAX as i64) as i32,
        )
        .await
    }
}
