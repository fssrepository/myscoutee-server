use super::admin_stats::{StatsSnapshot, stats_key};
use myscoutee_base::{
    common::{iso, parse_exact_instant},
    domain::administration::AdminTelemetryEvent,
};
use std::collections::HashMap;
use time::{Duration, OffsetDateTime, UtcOffset};

#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct MonitoringSnapshot {
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub generated_at_iso: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub source: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub health: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub last_telemetry_stream_id: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub counters: HashMap<String, i64>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub category_counters: HashMap<String, i64>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub node_counters: HashMap<String, i64>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub alert_counters: HashMap<String, i64>,
}
fn inc(m: &mut HashMap<String, i64>, key: &str, n: i64) {
    if let Some(value) = m.get_mut(key) {
        *value += n
    } else if !key.is_empty() {
        m.insert(key.to_owned(), n);
    }
}
impl StatsSnapshot {
    pub(super) fn apply_events(&mut self, events: &[AdminTelemetryEvent], now: OffsetDateTime) {
        self.generated_at_iso = iso(now);
        self.source = "http".into();
        for e in events {
            let key = stats_key(&e.event_key);
            if key.is_empty() {
                continue;
            }
            let domain = stats_key(&e.domain);
            let actor = e.actor_user_id.trim();
            let entity = e.entity_id.trim();
            let stamp = match e.occurred_at_iso.trim() {
                "" => self.generated_at_iso.as_str(),
                v => v,
            };
            let instant = parse_exact_instant(stamp);
            let day = instant
                .unwrap_or(now)
                .to_offset(UtcOffset::UTC)
                .date()
                .to_string();
            let counts = self.daily_activity.entry(day.clone()).or_default();
            let n = e.amount.unwrap_or(1).max(1);
            inc(&mut self.counters, &key, n);
            if !actor.is_empty() {
                self.user_first_seen
                    .entry(actor.into())
                    .or_insert_with(|| stamp.into());
                self.active_users.insert(actor.into(), stamp.into());
                inc(&mut self.user_activity_counts, actor, n);
                self.daily_active_users
                    .entry(day)
                    .or_default()
                    .insert(actor.into(), stamp.into());
            }
            let user = if entity.is_empty() { actor } else { entity };
            match key.as_str() {
                "profile.registered" => {
                    inc(counts, "registrations", n);
                    if !user.is_empty() {
                        self.user_first_seen
                            .entry(user.into())
                            .or_insert_with(|| stamp.into());
                    }
                }
                "profile.deleted" if !user.is_empty() => {
                    let start = self
                        .user_first_seen
                        .get(user)
                        .or_else(|| self.active_users.get(user))
                        .and_then(|v| parse_exact_instant(v));
                    let days = start
                        .zip(instant)
                        .map_or(0, |(a, b)| (b - a).whole_days().max(0));
                    self.departed_user_durations_days.insert(user.into(), days);
                    self.active_users.remove(user);
                }
                "rates.synced" => inc(counts, "ratings", n),
                "chat.message.sent" => inc(counts, "messages", n),
                _ => {}
            }
            let tag = |k: &str| e.tags.get(k).map(|v| v.trim()).unwrap_or_default();
            match domain.as_str() {
                "profiles" if !entity.is_empty() => {
                    if let Ok(fill) = tag("profileFillPercent").parse::<i64>() {
                        self.profile_fill_rates
                            .insert(entity.into(), fill.clamp(0, 100));
                    }
                }
                "events" => {
                    inc(counts, "events", n);
                    apply_entity(
                        &mut self.known_events,
                        &mut self.active_events,
                        entity,
                        &key,
                        stamp,
                    );
                    inc(&mut self.event_types, tag("eventType"), n);
                }
                "assets" => {
                    inc(counts, "assets", n);
                    apply_entity(
                        &mut self.known_assets,
                        &mut self.active_assets,
                        entity,
                        &key,
                        stamp,
                    );
                }
                _ => {}
            }
            if key.starts_with("admin.user.block")
                || key.starts_with("report.")
                || key.starts_with("feedback.")
                || key.ends_with(".failed")
            {
                inc(&mut self.attention, &key, n);
                inc(counts, "moderation", n)
            }
            inc(&mut self.top_cities, tag("city"), n);
            inc(&mut self.top_topics, tag("topic"), n);
        }
        let cutoff = (now.date() - Duration::days(45)).to_string();
        let retain = |k: &str| {
            k >= cutoff.as_str()
                || time::Date::parse(k, time::macros::format_description!("[year]-[month]-[day]"))
                    .is_err()
        };
        self.daily_activity.retain(|k, _| retain(k));
        self.daily_active_users.retain(|k, _| retain(k));
        let positive = [
            "profile.registered",
            "rates.synced",
            "event.synced",
            "event.members.changed",
            "asset.saved",
            "chat.message.sent",
        ]
        .iter()
        .filter_map(|&k| self.counters.get(k))
        .sum::<i64>();
        let risk = self.attention.values().sum::<i64>();
        let score = (92 + (positive / 25).min(8) - (risk * 5).min(55)).clamp(35, 100);
        self.health_score = Some(score);
        self.health_label_key = match score {
            80.. => "stats.health.good",
            60.. => "stats.health.watch",
            _ => "stats.health.risk",
        }
        .into();
        self.health_summary_key = "stats.health.summary".into();
    }
}
fn apply_entity(
    known: &mut HashMap<String, String>,
    active: &mut HashMap<String, String>,
    id: &str,
    key: &str,
    stamp: &str,
) {
    if id.is_empty() {
        return;
    }
    if key.contains("deleted") || key.contains("blocked") || key.contains("inactive") {
        active.remove(id);
        return;
    }
    known.insert(id.into(), stamp.into());
    active.insert(id.into(), stamp.into());
}
impl MonitoringSnapshot {
    pub(super) fn apply_events(&mut self, events: &[AdminTelemetryEvent], now: OffsetDateTime) {
        for e in events {
            let key = stats_key(&e.event_key);
            if key.is_empty() {
                continue;
            }
            let n = e.amount.unwrap_or(1).max(1);
            let domain = stats_key(&e.domain);
            let category = monitor_category(&key, &domain);
            inc(&mut self.counters, &key, n);
            inc(&mut self.category_counters, category, n);
            inc(
                &mut self.node_counters,
                &format!("{}.{}", category, monitor_node(category, &key)),
                n,
            );
            if ["failed", "blocked", "deleted", "purge", "reported"]
                .iter()
                .any(|k| key.contains(k))
            {
                inc(&mut self.alert_counters, category, n);
            }
        }
        self.generated_at_iso = iso(now);
        self.source = "http".into();
        self.health = if self.alert_counters.values().any(|&v| v > 0) {
            "watch"
        } else {
            "ok"
        }
        .into();
    }
}
fn monitor_category<'a>(k: &str, d: &'a str) -> &'a str {
    if k.starts_with("event.") || d == "events" {
        "events"
    } else if k.starts_with("asset.") || d == "assets" {
        "assets"
    } else if k.starts_with("rates.") || d == "matching" {
        "matching"
    } else if k.starts_with("chat.") || d == "chats" {
        "chat"
    } else if k.starts_with("notification.") || d == "notifications" {
        "notifications"
    } else if k.starts_with("profile.") || d == "profiles" || k.starts_with("admin.user.") {
        "users"
    } else if k.starts_with("admin.")
        || k.starts_with("job.")
        || k.starts_with("jobs.")
        || d == "jobs"
    {
        "jobs"
    } else if d.is_empty() {
        "system"
    } else {
        d
    }
}
fn monitor_node(category: &str, k: &str) -> &'static str {
    match category {
        "events" if k.contains("member") || k.contains("invite") => "members",
        "events" => "lifecycle",
        "assets" if k.contains("request") => "requests",
        "matching" => "rates",
        "chat" if k.contains("attachment") => "attachments",
        "chat" => "messages",
        "notifications" => "outbox",
        "jobs"
            if matches!(
                k,
                "admin.params.changed" | "admin.notification.rule.changed"
            ) || k.ends_with(".config.saved") =>
        {
            "config"
        }
        "jobs" if k.starts_with("jobs.run.") && k != "jobs.run.started" => "audit",
        "jobs" => "scheduler",
        _ => "writes",
    }
}
