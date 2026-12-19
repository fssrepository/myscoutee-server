use super::super::dto::admin_dtos::*;
use mongodb::{
    Database,
    bson::{Document, doc},
    error::Result,
};
use myscoutee_base::common::iso;
use std::collections::BTreeMap;
use time::OffsetDateTime;

struct Monitoring<'a> {
    data: &'a Document,
    filter: &'a str,
    state: AdminMonitoringState,
}
pub async fn monitoring_state(
    db: &Database,
    group: Option<&str>,
    filter: &str,
) -> Result<AdminMonitoringState> {
    let data = db
        .collection::<Document>("adminMonitoring")
        .find_one(doc! {"monitoringKey":group.unwrap_or("global")})
        .await?
        .unwrap_or_default();
    Ok(state(&data, filter))
}
fn state(data: &Document, filter: &str) -> AdminMonitoringState {
    let counts = BTreeMap::from([
        ("all", 0),
        ("watch", 0),
        ("domains", 0),
        ("delivery", 0),
        ("workers", 0),
    ]);
    let filter = filter.trim().to_ascii_lowercase();
    let filter = if counts.contains_key(filter.as_str()) {
        &filter
    } else {
        "all"
    };
    let property = |key: &str| {
        data.get_str(key)
            .ok()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let state = AdminMonitoringState {
        generated_at_iso: property("generatedAtIso")
            .unwrap_or_else(|| iso(OffsetDateTime::now_utc())),
        source: property("source").unwrap_or_else(|| "http".into()),
        health: "ok",
        filter_counts: counts,
        categories: vec![],
    };
    let mut m = Monitoring {
        data,
        filter,
        state,
    };
    users_category(&mut m);
    events_category(&mut m);
    members_category(&mut m);
    assets_category(&mut m);
    matching_category(&mut m);
    chat_category(&mut m);
    notifications_category(&mut m);
    jobs_category(&mut m);
    m.state
}
impl Monitoring<'_> {
    fn read(&self, map: &str, key: &str) -> i64 {
        self.data.get_document(map).map_or(0, |d| {
            d.get_i64(key)
                .or_else(|_| d.get_i32(key).map(i64::from))
                .unwrap_or_default()
        })
    }
    fn events(&self, key: &str) -> i64 {
        self.read("counters", key)
    }
    fn categories(&self, key: &str) -> i64 {
        self.read("categoryCounters", key)
    }
    fn nodes(&self, key: &str) -> i64 {
        self.read("nodeCounters", key)
    }
    fn alerts(&self, key: &str) -> i64 {
        self.read("alertCounters", key)
    }
    // Totals and health include hidden categories. Build details only for the selected filter.
    fn include(&mut self, key: &str, status: &'static str) -> bool {
        let group = match key {
            "notifications" => "delivery",
            "matching" | "jobs" => "workers",
            _ => "domains",
        };
        *self.state.filter_counts.entry("all").or_default() += 1;
        *self.state.filter_counts.entry(group).or_default() += 1;
        if status != "ok" {
            *self.state.filter_counts.entry("watch").or_default() += 1;
            if self.state.health != "alert" {
                self.state.health = status;
            }
        }
        self.filter == "all" || self.filter == group || self.filter == "watch" && status != "ok"
    }
}
fn health(alerts: i64, backlog: i64) -> &'static str {
    if alerts > 0 {
        "alert"
    } else if backlog > 0 {
        "watch"
    } else {
        "ok"
    }
}
fn compact(n: i64) -> String {
    if n >= 1000000 {
        format!("{}.{:01}M", n / 1000000, (n / 100000) % 10)
    } else if n >= 10000 {
        format!("{}k", n / 1000)
    } else if n >= 1000 {
        format!("{}.{}k", n / 1000, (n / 100) % 10)
    } else {
        n.to_string()
    }
}
type Label = &'static str;
fn category(
    key: Label,
    label_key: Label,
    summary_key: Label,
    icon: Label,
    tone: Label,
    health: Label,
    total: i64,
    nodes: Vec<AdminMonitoringNode>,
    edges: Vec<AdminMonitoringEdge>,
) -> AdminMonitoringCategory {
    AdminMonitoringCategory {
        key,
        label_key,
        summary_key,
        icon,
        tone,
        health,
        total: total.max(0),
        nodes,
        edges,
    }
}
fn node(
    id: Label,
    label_key: Label,
    icon: Label,
    kind: Label,
    tone: Label,
    metrics: Vec<AdminMonitoringMetric>,
) -> AdminMonitoringNode {
    AdminMonitoringNode {
        id,
        label_key,
        icon,
        kind,
        tone,
        metrics,
    }
}
fn metric(
    key: Label,
    label_key: Label,
    value: i64,
    tone: Label,
    status: Label,
    mut detail_rows: Vec<AdminMonitoringMetricDetailRow>,
) -> AdminMonitoringMetric {
    let value = value.max(0);
    let value_label = compact(value);
    if detail_rows.is_empty() {
        detail_rows.push(AdminMonitoringMetricDetailRow {
            key: "value",
            label_key,
            value_label: value_label.clone(),
            tone,
        });
    }
    AdminMonitoringMetric {
        key,
        label_key,
        value,
        value_label,
        tone,
        status,
        detail_rows,
    }
}
fn row(key: Label, label_key: Label, value: i64, tone: Label) -> AdminMonitoringMetricDetailRow {
    AdminMonitoringMetricDetailRow {
        key,
        label_key,
        value_label: compact(value.max(0)),
        tone,
    }
}
fn edge(from: Label, to: Label, label_key: Label, tone: Label, volume: i64) -> AdminMonitoringEdge {
    AdminMonitoringEdge {
        from,
        to,
        label_key,
        tone,
        volume: volume.max(0),
    }
}

fn users_category(m: &mut Monitoring) {
    let profile_writes = m.events("profile.registered")
        + m.events("profile.updated")
        + m.events("profile.deleted")
        + m.events("admin.user.blocked")
        + m.events("admin.user.unblocked");
    let deleted = m.events("profile.deleted");
    let status_propagation_signals = m.events("profile.deleted")
        + m.events("admin.user.blocked")
        + m.events("admin.user.unblocked");
    let state = health(m.alerts("users"), status_propagation_signals);
    if !m.include("users", state) {
        return;
    }
    let category = category(
        "users",
        "admin.monitoring.category.users",
        "admin.monitoring.category.users.summary",
        "person",
        "blue",
        state,
        std::cmp::max(m.categories("users"), profile_writes),
        vec![
            node(
                "users.ui",
                "admin.monitoring.node.profile.ui",
                "person",
                "source",
                "blue",
                vec![metric(
                    "profile-writes",
                    "admin.monitoring.metric.profile.writes",
                    profile_writes,
                    "blue",
                    "ok",
                    vec![],
                )],
            ),
            node(
                "users.model",
                "admin.monitoring.node.profile.model",
                "badge",
                "writeModel",
                "green",
                vec![
                    metric(
                        "registered",
                        "admin.monitoring.metric.registered",
                        m.events("profile.registered"),
                        "green",
                        "ok",
                        vec![],
                    ),
                    metric(
                        "deleted",
                        "admin.monitoring.metric.deleted",
                        deleted,
                        "red",
                        health(0, deleted),
                        vec![],
                    ),
                ],
            ),
            node(
                "users.status",
                "admin.monitoring.node.status.propagation",
                "rule",
                "worker",
                "gold",
                vec![metric(
                    "status-propagation-signals",
                    "admin.monitoring.metric.status.propagation.signals",
                    status_propagation_signals,
                    "gold",
                    health(0, status_propagation_signals),
                    vec![],
                )],
            ),
            node(
                "users.purge",
                "admin.monitoring.node.account.purge",
                "delete_sweep",
                "storage",
                "slate",
                vec![metric(
                    "purge-signals",
                    "admin.monitoring.metric.purge.signals",
                    m.nodes("users.writes"),
                    "slate",
                    "ok",
                    vec![],
                )],
            ),
        ],
        vec![
            edge(
                "users.ui",
                "users.model",
                "admin.monitoring.edge.write.path",
                "blue",
                profile_writes,
            ),
            edge(
                "users.model",
                "users.status",
                "admin.monitoring.edge.status.propagation",
                "gold",
                status_propagation_signals,
            ),
            edge(
                "users.status",
                "users.purge",
                "admin.monitoring.edge.gdpr.window",
                "slate",
                deleted,
            ),
        ],
    );
    m.state.categories.push(category);
}

fn events_category(m: &mut Monitoring) {
    let recompute_pending = m.nodes("queues.recompute.pending");
    let outbox_pending = m.nodes("queues.outbox.pending");
    let state = health(m.alerts("events"), recompute_pending + outbox_pending);
    if !m.include("events", state) {
        return;
    }
    let category = category(
        "events",
        "admin.monitoring.category.events",
        "admin.monitoring.category.events.summary",
        "event_available",
        "green",
        state,
        m.categories("events"),
        vec![
            node(
                "events.ui",
                "admin.monitoring.node.event.ui",
                "edit_calendar",
                "source",
                "blue",
                vec![metric(
                    "event-writes",
                    "admin.monitoring.metric.event.writes",
                    m.events("event.created")
                        + m.events("event.updated")
                        + m.events("event.status.changed"),
                    "blue",
                    "ok",
                    vec![
                        row(
                            "created",
                            "admin.monitoring.metric.created",
                            m.events("event.created"),
                            "green",
                        ),
                        row(
                            "updated",
                            "admin.monitoring.metric.updated",
                            m.events("event.updated"),
                            "blue",
                        ),
                    ],
                )],
            ),
            node(
                "events.model",
                "admin.monitoring.node.event.model",
                "storage",
                "writeModel",
                "green",
                vec![metric(
                    "event-model",
                    "admin.monitoring.metric.persisted.events",
                    m.nodes("events.lifecycle"),
                    "green",
                    "ok",
                    vec![],
                )],
            ),
            node(
                "events.recompute",
                "admin.monitoring.node.recompute.queue",
                "sync_alt",
                "queue",
                "gold",
                vec![metric(
                    "recompute-pending",
                    "admin.monitoring.metric.recompute.pending",
                    recompute_pending,
                    "gold",
                    health(0, recompute_pending),
                    vec![],
                )],
            ),
            node(
                "events.outbox",
                "admin.monitoring.node.notification.outbox",
                "outbox",
                "outbox",
                "purple",
                vec![metric(
                    "outbox-pending",
                    "admin.monitoring.metric.outbox.pending",
                    outbox_pending,
                    "purple",
                    health(0, outbox_pending),
                    vec![],
                )],
            ),
        ],
        vec![
            edge(
                "events.ui",
                "events.model",
                "admin.monitoring.edge.write.path",
                "blue",
                m.events("event.created") + m.events("event.updated"),
            ),
            edge(
                "events.model",
                "events.recompute",
                "admin.monitoring.edge.recompute",
                "gold",
                recompute_pending,
            ),
            edge(
                "events.recompute",
                "events.outbox",
                "admin.monitoring.edge.visible.changes",
                "purple",
                outbox_pending,
            ),
        ],
    );
    m.state.categories.push(category);
}

fn members_category(m: &mut Monitoring) {
    let outbox_pending = m.nodes("queues.outbox.pending");
    let member_changes = m.events("event.members.changed")
        + m.events("event.member.joined")
        + m.events("event.member.invited");
    let state = health(m.alerts("events"), outbox_pending);
    if !m.include("members", state) {
        return;
    }
    let category = category(
        "members",
        "admin.monitoring.category.members",
        "admin.monitoring.category.members.summary",
        "groups",
        "blue",
        state,
        std::cmp::max(m.categories("events"), member_changes),
        vec![
            node(
                "members.ui",
                "admin.monitoring.node.member.ui",
                "group_add",
                "source",
                "blue",
                vec![metric(
                    "member-changes",
                    "admin.monitoring.metric.member.changes",
                    member_changes,
                    "blue",
                    "ok",
                    vec![],
                )],
            ),
            node(
                "members.model",
                "admin.monitoring.node.member.model",
                "fact_check",
                "writeModel",
                "green",
                vec![metric(
                    "accepted-members",
                    "admin.monitoring.metric.accepted.members",
                    m.nodes("events.members"),
                    "green",
                    "ok",
                    vec![],
                )],
            ),
            node(
                "members.inviter",
                "admin.monitoring.node.auto.inviter",
                "person_add",
                "worker",
                "gold",
                vec![metric(
                    "invites",
                    "admin.monitoring.metric.invites",
                    m.events("event.member.invited"),
                    "gold",
                    "ok",
                    vec![],
                )],
            ),
            node(
                "members.outbox",
                "admin.monitoring.node.notification.outbox",
                "outbox",
                "outbox",
                "purple",
                vec![metric(
                    "pending-notifications",
                    "admin.monitoring.metric.outbox.pending",
                    outbox_pending,
                    "purple",
                    health(0, outbox_pending),
                    vec![],
                )],
            ),
        ],
        vec![
            edge(
                "members.ui",
                "members.model",
                "admin.monitoring.edge.membership.write",
                "blue",
                member_changes,
            ),
            edge(
                "members.model",
                "members.inviter",
                "admin.monitoring.edge.capacity.gate",
                "gold",
                m.events("event.member.invited"),
            ),
            edge(
                "members.inviter",
                "members.outbox",
                "admin.monitoring.edge.invite.delivery",
                "purple",
                outbox_pending,
            ),
        ],
    );
    m.state.categories.push(category);
}

fn assets_category(m: &mut Monitoring) {
    let recompute_pending = m.nodes("queues.recompute.pending");
    let outbox_pending = m.nodes("queues.outbox.pending");
    let writes =
        m.events("asset.created") + m.events("asset.updated") + m.events("asset.requests.changed");
    let state = health(m.alerts("assets"), recompute_pending + outbox_pending);
    if !m.include("assets", state) {
        return;
    }
    let category = category(
        "assets",
        "admin.monitoring.category.assets",
        "admin.monitoring.category.assets.summary",
        "inventory_2",
        "gold",
        state,
        std::cmp::max(m.categories("assets"), writes),
        vec![
            node(
                "assets.ui",
                "admin.monitoring.node.asset.ui",
                "inventory_2",
                "source",
                "gold",
                vec![metric(
                    "asset-writes",
                    "admin.monitoring.metric.asset.writes",
                    writes,
                    "gold",
                    "ok",
                    vec![],
                )],
            ),
            node(
                "assets.model",
                "admin.monitoring.node.asset.model",
                "storage",
                "writeModel",
                "green",
                vec![metric(
                    "requests",
                    "admin.monitoring.metric.asset.requests",
                    m.events("asset.requests.changed"),
                    "green",
                    "ok",
                    vec![],
                )],
            ),
            node(
                "assets.recompute",
                "admin.monitoring.node.recompute.queue",
                "sync_alt",
                "queue",
                "blue",
                vec![metric(
                    "recompute-pending",
                    "admin.monitoring.metric.recompute.pending",
                    recompute_pending,
                    "blue",
                    health(0, recompute_pending),
                    vec![],
                )],
            ),
            node(
                "assets.outbox",
                "admin.monitoring.node.notification.outbox",
                "outbox",
                "outbox",
                "purple",
                vec![metric(
                    "borrower-updates",
                    "admin.monitoring.metric.borrower.updates",
                    outbox_pending,
                    "purple",
                    health(0, outbox_pending),
                    vec![],
                )],
            ),
        ],
        vec![
            edge(
                "assets.ui",
                "assets.model",
                "admin.monitoring.edge.write.path",
                "gold",
                writes,
            ),
            edge(
                "assets.model",
                "assets.recompute",
                "admin.monitoring.edge.recompute",
                "blue",
                recompute_pending,
            ),
            edge(
                "assets.recompute",
                "assets.outbox",
                "admin.monitoring.edge.availability.delivery",
                "purple",
                outbox_pending,
            ),
        ],
    );
    m.state.categories.push(category);
}

fn matching_category(m: &mut Monitoring) {
    let recompute_pending = m.nodes("queues.recompute.pending");
    let recompute_running = m.nodes("queues.recompute.running");
    let recompute_failed = m.nodes("queues.recompute.failed");
    let rates = m.events("rates.synced");
    let state = health(recompute_failed, recompute_pending);
    if !m.include("matching", state) {
        return;
    }
    let category = category(
        "matching",
        "admin.monitoring.category.matching",
        "admin.monitoring.category.matching.summary",
        "hub",
        "purple",
        state,
        std::cmp::max(m.categories("matching"), rates),
        vec![
            node(
                "matching.rates",
                "admin.monitoring.node.rates",
                "star",
                "source",
                "purple",
                vec![metric(
                    "rates-synced",
                    "admin.monitoring.metric.rates.synced",
                    rates,
                    "purple",
                    "ok",
                    vec![],
                )],
            ),
            node(
                "matching.queue",
                "admin.monitoring.node.recompute.queue",
                "pending_actions",
                "queue",
                "gold",
                vec![
                    metric(
                        "recompute-pending",
                        "admin.monitoring.metric.recompute.pending",
                        recompute_pending,
                        "gold",
                        health(0, recompute_pending),
                        vec![],
                    ),
                    metric(
                        "recompute-running",
                        "admin.monitoring.metric.recompute.running",
                        recompute_running,
                        "blue",
                        "ok",
                        vec![],
                    ),
                    metric(
                        "recompute-failed",
                        "admin.monitoring.metric.recompute.failed",
                        recompute_failed,
                        "red",
                        health(recompute_failed, 0),
                        vec![],
                    ),
                ],
            ),
            node(
                "matching.worker",
                "admin.monitoring.node.affinity.worker",
                "ssid_chart",
                "worker",
                "blue",
                vec![metric(
                    "affinity-updates",
                    "admin.monitoring.metric.affinity.updates",
                    m.nodes("matching.rates"),
                    "blue",
                    "ok",
                    vec![],
                )],
            ),
            node(
                "matching.read",
                "admin.monitoring.node.discovery.read.model",
                "travel_explore",
                "readModel",
                "green",
                vec![metric(
                    "visible-scores",
                    "admin.monitoring.metric.visible.scores",
                    rates,
                    "green",
                    "ok",
                    vec![],
                )],
            ),
        ],
        vec![
            edge(
                "matching.rates",
                "matching.queue",
                "admin.monitoring.edge.recompute",
                "gold",
                rates,
            ),
            edge(
                "matching.queue",
                "matching.worker",
                "admin.monitoring.edge.worker.pickup",
                "blue",
                recompute_running,
            ),
            edge(
                "matching.worker",
                "matching.read",
                "admin.monitoring.edge.read.model",
                "green",
                rates,
            ),
        ],
    );
    m.state.categories.push(category);
}

fn chat_category(m: &mut Monitoring) {
    let outbox_pending = m.nodes("queues.outbox.pending");
    let messages = m.events("chat.message.sent");
    let state = health(m.alerts("chat"), outbox_pending);
    if !m.include("chat", state) {
        return;
    }
    let category = category(
        "chat",
        "admin.monitoring.category.chat",
        "admin.monitoring.category.chat.summary",
        "forum",
        "blue",
        state,
        std::cmp::max(m.categories("chat"), messages),
        vec![
            node(
                "chat.ui",
                "admin.monitoring.node.chat.ui",
                "chat",
                "source",
                "blue",
                vec![metric(
                    "messages",
                    "admin.monitoring.metric.messages",
                    messages,
                    "blue",
                    "ok",
                    vec![],
                )],
            ),
            node(
                "chat.stream",
                "admin.monitoring.node.chat.stream",
                "stream",
                "writeModel",
                "green",
                vec![metric(
                    "stream-events",
                    "admin.monitoring.metric.stream.events",
                    m.nodes("chat.messages"),
                    "green",
                    "ok",
                    vec![],
                )],
            ),
            node(
                "chat.attachments",
                "admin.monitoring.node.attachment.lifecycle",
                "attachment",
                "storage",
                "gold",
                vec![metric(
                    "attachment-checks",
                    "admin.monitoring.metric.attachment.checks",
                    m.events("chat.attachment.checked"),
                    "gold",
                    "ok",
                    vec![],
                )],
            ),
            node(
                "chat.outbox",
                "admin.monitoring.node.notification.outbox",
                "outbox",
                "outbox",
                "purple",
                vec![metric(
                    "push-pending",
                    "admin.monitoring.metric.outbox.pending",
                    outbox_pending,
                    "purple",
                    health(0, outbox_pending),
                    vec![],
                )],
            ),
        ],
        vec![
            edge(
                "chat.ui",
                "chat.stream",
                "admin.monitoring.edge.write.path",
                "blue",
                messages,
            ),
            edge(
                "chat.stream",
                "chat.attachments",
                "admin.monitoring.edge.attachment.lifecycle",
                "gold",
                m.events("chat.attachment.checked"),
            ),
            edge(
                "chat.stream",
                "chat.outbox",
                "admin.monitoring.edge.push.intent",
                "purple",
                outbox_pending,
            ),
        ],
    );
    m.state.categories.push(category);
}

fn notifications_category(m: &mut Monitoring) {
    let outbox_pending = m.nodes("queues.outbox.pending");
    let outbox_running = m.nodes("queues.outbox.running");
    let outbox_failed = m.nodes("queues.outbox.failed");
    let outbox_sent = m.nodes("queues.outbox.sent");
    let state = health(outbox_failed, outbox_pending);
    if !m.include("notifications", state) {
        return;
    }
    let category = category(
        "notifications",
        "admin.monitoring.category.notifications",
        "admin.monitoring.category.notifications.summary",
        "notifications_active",
        "red",
        state,
        std::cmp::max(
            m.categories("notifications"),
            outbox_pending + outbox_running + outbox_failed,
        ),
        vec![
            node(
                "notifications.intent",
                "admin.monitoring.node.notification.intent",
                "edit_notifications",
                "source",
                "blue",
                vec![metric(
                    "intents",
                    "admin.monitoring.metric.notification.intents",
                    m.nodes("notifications.outbox"),
                    "blue",
                    "ok",
                    vec![],
                )],
            ),
            node(
                "notifications.outbox",
                "admin.monitoring.node.notification.outbox",
                "outbox",
                "outbox",
                "purple",
                vec![
                    metric(
                        "outbox-pending",
                        "admin.monitoring.metric.outbox.pending",
                        outbox_pending,
                        "purple",
                        health(0, outbox_pending),
                        vec![],
                    ),
                    metric(
                        "outbox-running",
                        "admin.monitoring.metric.outbox.running",
                        outbox_running,
                        "blue",
                        "ok",
                        vec![],
                    ),
                    metric(
                        "outbox-failed",
                        "admin.monitoring.metric.outbox.failed",
                        outbox_failed,
                        "red",
                        health(outbox_failed, 0),
                        vec![],
                    ),
                ],
            ),
            node(
                "notifications.firebase",
                "admin.monitoring.node.firebase",
                "cloud_upload",
                "external",
                "gold",
                vec![metric(
                    "sent",
                    "admin.monitoring.metric.outbox.sent",
                    outbox_sent,
                    "green",
                    "ok",
                    vec![],
                )],
            ),
            node(
                "notifications.tokens",
                "admin.monitoring.node.device.tokens",
                "phonelink_ring",
                "storage",
                "green",
                vec![metric(
                    "token-cleanup",
                    "admin.monitoring.metric.token.cleanup",
                    m.events("notification.tokens.removed"),
                    "green",
                    "ok",
                    vec![],
                )],
            ),
        ],
        vec![
            edge(
                "notifications.intent",
                "notifications.outbox",
                "admin.monitoring.edge.outbox.persist",
                "purple",
                outbox_pending,
            ),
            edge(
                "notifications.outbox",
                "notifications.firebase",
                "admin.monitoring.edge.firebase.batch",
                "gold",
                outbox_running + outbox_sent,
            ),
            edge(
                "notifications.firebase",
                "notifications.tokens",
                "admin.monitoring.edge.token.cleanup",
                "green",
                m.events("notification.tokens.removed"),
            ),
        ],
    );
    m.state.categories.push(category);
}

fn jobs_category(m: &mut Monitoring) {
    let config_changes = m.events("admin.params.changed")
        + m.events("jobs.config.saved")
        + m.events("admin.notification.rule.changed");
    let admin_changes =
        config_changes + m.events("admin.user.blocked") + m.events("admin.user.unblocked");
    let scheduled_triggers = m.events("jobs.run.started");
    let terminal_runs =
        m.events("jobs.run.completed") + m.events("jobs.run.failed") + m.events("jobs.run.skipped");
    let state = health(m.alerts("jobs"), 0);
    if !m.include("jobs", state) {
        return;
    }
    let category = category(
        "jobs",
        "admin.monitoring.category.jobs",
        "admin.monitoring.category.jobs.summary",
        "pending_actions",
        "slate",
        state,
        std::cmp::max(m.categories("jobs"), admin_changes),
        vec![
            node(
                "jobs.admin",
                "admin.monitoring.node.admin.ui",
                "admin_panel_settings",
                "source",
                "slate",
                vec![metric(
                    "admin-changes",
                    "admin.monitoring.metric.admin.changes",
                    admin_changes,
                    "slate",
                    "ok",
                    vec![],
                )],
            ),
            node(
                "jobs.config",
                "admin.monitoring.node.job.config",
                "tune",
                "writeModel",
                "blue",
                vec![metric(
                    "config-changes",
                    "admin.monitoring.metric.config.changes",
                    config_changes,
                    "blue",
                    "ok",
                    vec![],
                )],
            ),
            node(
                "jobs.scheduler",
                "admin.monitoring.node.scheduler",
                "schedule",
                "worker",
                "gold",
                vec![metric(
                    "scheduled-triggers",
                    "admin.monitoring.metric.scheduled.triggers",
                    scheduled_triggers,
                    "gold",
                    "ok",
                    vec![],
                )],
            ),
            node(
                "jobs.audit",
                "admin.monitoring.node.audit.trail",
                "history",
                "storage",
                "green",
                vec![metric(
                    "audit-events",
                    "admin.monitoring.metric.audit.events",
                    terminal_runs,
                    "green",
                    "ok",
                    vec![],
                )],
            ),
        ],
        vec![
            edge(
                "jobs.admin",
                "jobs.config",
                "admin.monitoring.edge.config.write",
                "blue",
                config_changes,
            ),
            edge(
                "jobs.config",
                "jobs.scheduler",
                "admin.monitoring.edge.worker.pickup",
                "gold",
                scheduled_triggers,
            ),
            edge(
                "jobs.scheduler",
                "jobs.audit",
                "admin.monitoring.edge.audit",
                "green",
                terminal_runs,
            ),
        ],
    );
    m.state.categories.push(category);
}
