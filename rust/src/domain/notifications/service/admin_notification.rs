use crate::domain::email::service::email_process_catalog as catalog;
use axum::http::StatusCode;
use mongodb::error::Result;
use myscoutee_base::{
    common::iso,
    domain::notifications::{
        NotificationRuleConfig as Rule,
        service::{
            notification_rule_registry::{JobRule, NotificationRuleRegistry},
            notification_rule_schedule::next_scheduled_run_at_iso,
        },
    },
};
use myscoutee_base::{
    common::redis::Client,
    domain::administration::{AdminTelemetryEvent, service::admin_telemetry},
};
use serde::Serialize;
use serde_json::{Value, json};
use std::sync::Arc;
use time::OffsetDateTime;

pub struct AdminNotifications {
    pub registry: Arc<NotificationRuleRegistry>,
    pub group: Option<String>,
}

#[derive(Default, Serialize)]
struct ProcessCounts {
    all: usize,
    active: usize,
    suspended: usize,
    running: usize,
    failed: usize,
}

fn process_status(rule: &Rule) -> &'static str {
    let state = rule.run_state.as_ref();
    let current = state
        .map_or("", |s| s.current_status.trim())
        .to_ascii_lowercase();
    if current == "running" {
        return "running";
    }
    let last = state
        .map_or("", |s| s.last_run_status.trim())
        .to_ascii_lowercase();
    let last = if last.is_empty() {
        current.as_str()
    } else {
        last.as_str()
    };
    if matches!(last, "failed" | "error" | "missed" | "skipped") {
        return "failed";
    }
    if rule.enabled != Some(true) || current == "suspended" {
        return "suspended";
    }
    "ready"
}

fn process_rules<'a>(rules: &'a [Rule], filter: &str) -> (Vec<&'a Rule>, ProcessCounts) {
    let mut counts = ProcessCounts::default();
    let filter = filter.trim().to_ascii_lowercase();
    let all = !matches!(
        filter.as_str(),
        "active" | "running" | "failed" | "suspended"
    );
    let mut selected = Vec::with_capacity(rules.len());
    for rule in rules {
        // The unfiltered view includes event-driven rules. Counters only cover processes.
        if rule.trigger_kind.trim() != "scheduled_process" {
            if all {
                selected.push(rule)
            }
            continue;
        }
        counts.all += 1;
        let status = process_status(rule);
        match status {
            "suspended" => counts.suspended += 1,
            "running" => counts.running += 1,
            "failed" => counts.failed += 1,
            _ => {}
        }
        let active = rule.enabled == Some(true) && status != "failed";
        if active {
            counts.active += 1
        }
        if all || filter == status || (filter == "active" && active) {
            selected.push(rule)
        }
    }
    (selected, counts)
}

impl AdminNotifications {
    pub async fn save(
        &self,
        redis: &Client,
        actor: &str,
        filter: &str,
        rules: Vec<Rule>,
    ) -> std::result::Result<Value, StatusCode> {
        let count = rules.len() as i64;
        let accepted = self
            .registry
            .save_rules(self.group.as_deref(), rules, actor, |key| {
                matches!(
                    key,
                    "event-random-groups"
                        | "event-auto-inviter"
                        | "event-tournament-review"
                        | "event-counter-expiry"
                        | "event-checkout-basket-purge"
                )
            })
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        if !accepted {
            return Err(StatusCode::BAD_REQUEST);
        }
        let result = self
            .state(filter)
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        admin_telemetry::record(
            redis,
            self.registry.demo,
            self.group.as_deref(),
            AdminTelemetryEvent {
                event_key: "jobs.config.saved".into(),
                domain: "jobs".into(),
                actor_user_id: actor.into(),
                amount: Some(count),
                ..Default::default()
            },
        )
        .await;
        Ok(result)
    }

    pub async fn state(&self, filter: &str) -> Result<Value> {
        let rules = self.registry.rules(self.group.as_deref()).await?;
        let (selected, counts) = process_rules(&rules, filter);
        let mut result = Vec::with_capacity(selected.len());
        for rule in selected {
            result.push(self.view(rule).await?);
        }
        let templates =
            catalog::enabled_templates(&self.registry.db, self.group.as_deref()).await?;
        Ok(
            json!({"rules":result,"emailTemplates":templates,"filterCounts":counts,"updatedDate":iso(OffsetDateTime::now_utc())}),
        )
    }

    pub async fn runtime(&self, key: &str) -> Result<Option<Value>> {
        let job = JobRule {
            registry: self.registry.clone(),
            group: self.group.clone(),
            key: key.trim().into(),
        };
        let Some(rule) = job.find().await? else {
            return Ok(None);
        };
        self.view(&rule).await.map(Some)
    }

    async fn view(&self, rule: &Rule) -> Result<Value> {
        let tasks = if rule.rule_key == "scheduled-messages" {
            catalog::recent_task_results(&self.registry.db, self.group.as_deref()).await?
        } else {
            Vec::new()
        };
        let manageable = rule
            .admin_manageable
            .unwrap_or_else(|| rule.rule_key.trim() == "event-random-groups");
        let empty = Default::default();
        let state = rule.run_state.as_ref().unwrap_or(&empty);
        let next = next_scheduled_run_at_iso(rule, OffsetDateTime::now_utc());
        let runtime = json!({
          "currentStatus":state.current_status,"progressPercent":state.progress_percent,"progressDetail":state.progress_detail,
          "startedAtIso":state.started_at_iso,"finishedAtIso":state.finished_at_iso,"durationMillis":state.duration_millis,
          "lastRunAtIso":state.last_run_at_iso,"nextRunAtIso":next,"lastRunStatus":state.last_run_status,
          "lastRunDetail":state.last_run_detail,"lastRunCount":state.last_run_count,"lastRunUser":state.last_run_user,
          "pendingCount":state.pending_count.unwrap_or_default().max(0),
          "pendingCountUnit":state.pending_count_unit,"pendingCountUpdatedAtIso":state.pending_count_updated_at_iso,
        });
        Ok(json!({
         "id":rule.id,"ruleKey":rule.rule_key,"label":rule.label,"category":rule.category,
         "description":rule.description,"actionKey":rule.action_key,"triggerKind":rule.trigger_kind,
         "enabled":rule.enabled,"manualRunEnabled":rule.manual_run_enabled,"adminManageable":manageable,
         "priority":rule.priority,"channels":rule.channels.as_ref().unwrap_or(&Default::default()),
         "timing":rule.timing.as_ref().unwrap_or(&Default::default()),"scheduleSlots":rule.schedule_slots,
         "parameters":rule.parameters,"message":rule.message.as_ref().unwrap_or(&Default::default()),
         "runState":runtime,"runHistory":rule.run_history,"taskResults":tasks,
         "updatedDate":rule.updated_date,"updatedUser":rule.updated_user,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use myscoutee_base::domain::notifications::RunState;
    #[test]
    fn process_filter_counts() {
        let rule = |key: &str, enabled: bool, current: &str, last: &str| Rule {
            rule_key: key.into(),
            enabled: Some(enabled),
            trigger_kind: "scheduled_process".into(),
            run_state: Some(RunState {
                current_status: current.into(),
                last_run_status: last.into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let rules = [
            rule("ready", true, "idle", ""),
            rule("suspended", false, "suspended", ""),
            rule("running", true, "running", ""),
            rule("failed", true, "completed", "failed"),
            rule("missed", true, "completed", "skipped"),
            Rule {
                trigger_kind: "event".into(),
                ..Default::default()
            },
        ];
        let (failed, counts) = process_rules(&rules, " failed ");
        assert_eq!(
            json!(counts),
            json!({"all":5,"active":2,"suspended":1,"running":1,"failed":2})
        );
        assert_eq!(
            failed
                .iter()
                .map(|r| r.rule_key.as_str())
                .collect::<Vec<_>>(),
            ["failed", "missed"]
        );
        assert_eq!(process_rules(&rules, "all").0.len(), rules.len());
    }
}
