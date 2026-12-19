package service

import (
	"cmp"
	"context"
	"fmt"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"github.com/fssrepository/myscoutee-server/go/domain/administration/dto"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"strconv"
	"strings"
	"time"
)

type monitoringSnapshot struct {
	LastTelemetryStreamID string           `bson:"lastTelemetryStreamId"`
	Health                string           `bson:"health"`
	Generated             string           `bson:"generatedAtIso"`
	Source                string           `bson:"source"`
	Events                map[string]int64 `bson:"counters"`
	Categories            map[string]int64 `bson:"categoryCounters"`
	Nodes                 map[string]int64 `bson:"nodeCounters"`
	Alerts                map[string]int64 `bson:"alertCounters"`
}

type monitoring struct {
	events, categories, nodes, alerts map[string]int64
	filter                            string
	state                             *dto.AdminMonitoringState
}

func snapshotKey(group *string) string {
	if group != nil {
		return *group
	}
	return "global"
}
func MonitoringState(ctx context.Context, db *mongo.Database, group *string, filter string) (dto.AdminMonitoringState, error) {
	record, err := store.One[monitoringSnapshot](db.Collection("adminMonitoring").FindOne(ctx, bson.M{"monitoringKey": snapshotKey(group)}))
	if err != nil {
		return dto.AdminMonitoringState{}, err
	}
	if record == nil {
		record = &monitoringSnapshot{}
	}
	return record.state(filter), nil
}

func (s monitoringSnapshot) state(filter string) dto.AdminMonitoringState {
	state := dto.AdminMonitoringState{GeneratedAtIso: strings.TrimSpace(s.Generated), Source: cmp.Or(strings.TrimSpace(s.Source), "http"), Health: "ok", FilterCounts: map[string]int{"all": 0, "watch": 0, "domains": 0, "delivery": 0, "workers": 0}, Categories: []dto.AdminMonitoringCategory{}}
	if state.GeneratedAtIso == "" {
		state.GeneratedAtIso = util.ISO(time.Now())
	}
	m := monitoring{s.Events, s.Categories, s.Nodes, s.Alerts, strings.ToLower(strings.TrimSpace(filter)), &state}
	if _, ok := state.FilterCounts[m.filter]; !ok {
		m.filter = "all"
	}
	m.usersCategory()
	m.eventsCategory()
	m.membersCategory()
	m.assetsCategory()
	m.matchingCategory()
	m.chatCategory()
	m.notificationsCategory()
	m.jobsCategory()
	return state
}

// Totals and health include hidden categories. Build details only for the selected filter.
func (m monitoring) include(key, status string) bool {
	group := "domains"
	switch key {
	case "notifications":
		group = "delivery"
	case "matching", "jobs":
		group = "workers"
	}
	m.state.FilterCounts["all"]++
	m.state.FilterCounts[group]++
	if status != "ok" {
		m.state.FilterCounts["watch"]++
		if m.state.Health != "alert" {
			m.state.Health = status
		}
	}
	return m.filter == "all" || m.filter == group || m.filter == "watch" && status != "ok"
}
func health(alerts, backlog int64) string {
	if alerts > 0 {
		return "alert"
	}
	if backlog > 0 {
		return "watch"
	}
	return "ok"
}
func compact(n int64) string {
	switch {
	case n >= 1000000:
		return fmt.Sprintf("%.1fM", float64(n/100000)/10)
	case n >= 10000:
		return strconv.FormatInt(n/1000, 10) + "k"
	case n >= 1000:
		return fmt.Sprintf("%.1fk", float64(n/100)/10)
	}
	return strconv.FormatInt(n, 10)
}
func (m monitoring) category(key, label, summary, icon, tone, status string, total int64, nodes []dto.AdminMonitoringNode, edges []dto.AdminMonitoringEdge) {
	m.state.Categories = append(m.state.Categories, dto.AdminMonitoringCategory{Key: key, LabelKey: label, SummaryKey: summary, Icon: icon, Tone: tone, Health: status, Total: max(0, total), Nodes: nodes, Edges: edges})
}
func node(id, label, icon, kind, tone string, metrics []dto.AdminMonitoringMetric) dto.AdminMonitoringNode {
	return dto.AdminMonitoringNode{ID: id, LabelKey: label, Icon: icon, Kind: kind, Tone: tone, Metrics: metrics}
}
func metric(key, label string, value int64, tone, status string, details []dto.AdminMonitoringMetricDetailRow) dto.AdminMonitoringMetric {
	value = max(0, value)
	s := compact(value)
	if details == nil {
		details = []dto.AdminMonitoringMetricDetailRow{{Key: "value", LabelKey: label, ValueLabel: s, Tone: tone}}
	}
	return dto.AdminMonitoringMetric{Key: key, LabelKey: label, Value: value, ValueLabel: s, Tone: tone, Status: status, DetailRows: details}
}
func row(key, label string, value int64, tone string) dto.AdminMonitoringMetricDetailRow {
	return dto.AdminMonitoringMetricDetailRow{Key: key, LabelKey: label, ValueLabel: compact(max(0, value)), Tone: tone}
}
func edge(from, to, label, tone string, value int64) dto.AdminMonitoringEdge {
	return dto.AdminMonitoringEdge{From: from, To: to, LabelKey: label, Tone: tone, Volume: max(0, value)}
}

func (m monitoring) usersCategory() {
	profileWrites := m.events["profile.registered"] + m.events["profile.updated"] + m.events["profile.deleted"] + m.events["admin.user.blocked"] + m.events["admin.user.unblocked"]
	deleted := m.events["profile.deleted"]
	statusPropagationSignals := m.events["profile.deleted"] + m.events["admin.user.blocked"] + m.events["admin.user.unblocked"]
	state := health(m.alerts["users"], statusPropagationSignals)
	if !m.include("users", state) {
		return
	}
	m.category("users", "admin.monitoring.category.users", "admin.monitoring.category.users.summary", "person", "blue", state, max(m.categories["users"], profileWrites),
		[]dto.AdminMonitoringNode{
			node("users.ui", "admin.monitoring.node.profile.ui", "person", "source", "blue", []dto.AdminMonitoringMetric{
				metric("profile-writes", "admin.monitoring.metric.profile.writes", profileWrites, "blue", "ok", nil),
			}),
			node("users.model", "admin.monitoring.node.profile.model", "badge", "writeModel", "green", []dto.AdminMonitoringMetric{
				metric("registered", "admin.monitoring.metric.registered", m.events["profile.registered"], "green", "ok", nil),
				metric("deleted", "admin.monitoring.metric.deleted", deleted, "red", health(0, deleted), nil),
			}),
			node("users.status", "admin.monitoring.node.status.propagation", "rule", "worker", "gold", []dto.AdminMonitoringMetric{
				metric("status-propagation-signals", "admin.monitoring.metric.status.propagation.signals", statusPropagationSignals, "gold", health(0, statusPropagationSignals), nil),
			}),
			node("users.purge", "admin.monitoring.node.account.purge", "delete_sweep", "storage", "slate", []dto.AdminMonitoringMetric{
				metric("purge-signals", "admin.monitoring.metric.purge.signals", m.nodes["users.writes"], "slate", "ok", nil),
			}),
		},
		[]dto.AdminMonitoringEdge{
			edge("users.ui", "users.model", "admin.monitoring.edge.write.path", "blue", profileWrites),
			edge("users.model", "users.status", "admin.monitoring.edge.status.propagation", "gold", statusPropagationSignals),
			edge("users.status", "users.purge", "admin.monitoring.edge.gdpr.window", "slate", deleted),
		})
}

func (m monitoring) eventsCategory() {
	recomputePending := m.nodes["queues.recompute.pending"]
	outboxPending := m.nodes["queues.outbox.pending"]
	state := health(m.alerts["events"], recomputePending+outboxPending)
	if !m.include("events", state) {
		return
	}
	m.category("events", "admin.monitoring.category.events", "admin.monitoring.category.events.summary", "event_available", "green", state, m.categories["events"],
		[]dto.AdminMonitoringNode{
			node("events.ui", "admin.monitoring.node.event.ui", "edit_calendar", "source", "blue", []dto.AdminMonitoringMetric{
				metric("event-writes", "admin.monitoring.metric.event.writes", m.events["event.created"]+m.events["event.updated"]+m.events["event.status.changed"], "blue", "ok", []dto.AdminMonitoringMetricDetailRow{
					row("created", "admin.monitoring.metric.created", m.events["event.created"], "green"),
					row("updated", "admin.monitoring.metric.updated", m.events["event.updated"], "blue"),
				}),
			}),
			node("events.model", "admin.monitoring.node.event.model", "storage", "writeModel", "green", []dto.AdminMonitoringMetric{
				metric("event-model", "admin.monitoring.metric.persisted.events", m.nodes["events.lifecycle"], "green", "ok", nil),
			}),
			node("events.recompute", "admin.monitoring.node.recompute.queue", "sync_alt", "queue", "gold", []dto.AdminMonitoringMetric{
				metric("recompute-pending", "admin.monitoring.metric.recompute.pending", recomputePending, "gold", health(0, recomputePending), nil),
			}),
			node("events.outbox", "admin.monitoring.node.notification.outbox", "outbox", "outbox", "purple", []dto.AdminMonitoringMetric{
				metric("outbox-pending", "admin.monitoring.metric.outbox.pending", outboxPending, "purple", health(0, outboxPending), nil),
			}),
		},
		[]dto.AdminMonitoringEdge{
			edge("events.ui", "events.model", "admin.monitoring.edge.write.path", "blue", m.events["event.created"]+m.events["event.updated"]),
			edge("events.model", "events.recompute", "admin.monitoring.edge.recompute", "gold", recomputePending),
			edge("events.recompute", "events.outbox", "admin.monitoring.edge.visible.changes", "purple", outboxPending),
		})
}

func (m monitoring) membersCategory() {
	outboxPending := m.nodes["queues.outbox.pending"]
	memberChanges := m.events["event.members.changed"] + m.events["event.member.joined"] + m.events["event.member.invited"]
	state := health(m.alerts["events"], outboxPending)
	if !m.include("members", state) {
		return
	}
	m.category("members", "admin.monitoring.category.members", "admin.monitoring.category.members.summary", "groups", "blue", state, max(m.categories["events"], memberChanges),
		[]dto.AdminMonitoringNode{
			node("members.ui", "admin.monitoring.node.member.ui", "group_add", "source", "blue", []dto.AdminMonitoringMetric{
				metric("member-changes", "admin.monitoring.metric.member.changes", memberChanges, "blue", "ok", nil),
			}),
			node("members.model", "admin.monitoring.node.member.model", "fact_check", "writeModel", "green", []dto.AdminMonitoringMetric{
				metric("accepted-members", "admin.monitoring.metric.accepted.members", m.nodes["events.members"], "green", "ok", nil),
			}),
			node("members.inviter", "admin.monitoring.node.auto.inviter", "person_add", "worker", "gold", []dto.AdminMonitoringMetric{
				metric("invites", "admin.monitoring.metric.invites", m.events["event.member.invited"], "gold", "ok", nil),
			}),
			node("members.outbox", "admin.monitoring.node.notification.outbox", "outbox", "outbox", "purple", []dto.AdminMonitoringMetric{
				metric("pending-notifications", "admin.monitoring.metric.outbox.pending", outboxPending, "purple", health(0, outboxPending), nil),
			}),
		},
		[]dto.AdminMonitoringEdge{
			edge("members.ui", "members.model", "admin.monitoring.edge.membership.write", "blue", memberChanges),
			edge("members.model", "members.inviter", "admin.monitoring.edge.capacity.gate", "gold", m.events["event.member.invited"]),
			edge("members.inviter", "members.outbox", "admin.monitoring.edge.invite.delivery", "purple", outboxPending),
		})
}

func (m monitoring) assetsCategory() {
	recomputePending := m.nodes["queues.recompute.pending"]
	outboxPending := m.nodes["queues.outbox.pending"]
	writes := m.events["asset.created"] + m.events["asset.updated"] + m.events["asset.requests.changed"]
	state := health(m.alerts["assets"], recomputePending+outboxPending)
	if !m.include("assets", state) {
		return
	}
	m.category("assets", "admin.monitoring.category.assets", "admin.monitoring.category.assets.summary", "inventory_2", "gold", state, max(m.categories["assets"], writes),
		[]dto.AdminMonitoringNode{
			node("assets.ui", "admin.monitoring.node.asset.ui", "inventory_2", "source", "gold", []dto.AdminMonitoringMetric{
				metric("asset-writes", "admin.monitoring.metric.asset.writes", writes, "gold", "ok", nil),
			}),
			node("assets.model", "admin.monitoring.node.asset.model", "storage", "writeModel", "green", []dto.AdminMonitoringMetric{
				metric("requests", "admin.monitoring.metric.asset.requests", m.events["asset.requests.changed"], "green", "ok", nil),
			}),
			node("assets.recompute", "admin.monitoring.node.recompute.queue", "sync_alt", "queue", "blue", []dto.AdminMonitoringMetric{
				metric("recompute-pending", "admin.monitoring.metric.recompute.pending", recomputePending, "blue", health(0, recomputePending), nil),
			}),
			node("assets.outbox", "admin.monitoring.node.notification.outbox", "outbox", "outbox", "purple", []dto.AdminMonitoringMetric{
				metric("borrower-updates", "admin.monitoring.metric.borrower.updates", outboxPending, "purple", health(0, outboxPending), nil),
			}),
		},
		[]dto.AdminMonitoringEdge{
			edge("assets.ui", "assets.model", "admin.monitoring.edge.write.path", "gold", writes),
			edge("assets.model", "assets.recompute", "admin.monitoring.edge.recompute", "blue", recomputePending),
			edge("assets.recompute", "assets.outbox", "admin.monitoring.edge.availability.delivery", "purple", outboxPending),
		})
}

func (m monitoring) matchingCategory() {
	recomputePending := m.nodes["queues.recompute.pending"]
	recomputeRunning := m.nodes["queues.recompute.running"]
	recomputeFailed := m.nodes["queues.recompute.failed"]
	rates := m.events["rates.synced"]
	state := health(recomputeFailed, recomputePending)
	if !m.include("matching", state) {
		return
	}
	m.category("matching", "admin.monitoring.category.matching", "admin.monitoring.category.matching.summary", "hub", "purple", state, max(m.categories["matching"], rates),
		[]dto.AdminMonitoringNode{
			node("matching.rates", "admin.monitoring.node.rates", "star", "source", "purple", []dto.AdminMonitoringMetric{
				metric("rates-synced", "admin.monitoring.metric.rates.synced", rates, "purple", "ok", nil),
			}),
			node("matching.queue", "admin.monitoring.node.recompute.queue", "pending_actions", "queue", "gold", []dto.AdminMonitoringMetric{
				metric("recompute-pending", "admin.monitoring.metric.recompute.pending", recomputePending, "gold", health(0, recomputePending), nil),
				metric("recompute-running", "admin.monitoring.metric.recompute.running", recomputeRunning, "blue", "ok", nil),
				metric("recompute-failed", "admin.monitoring.metric.recompute.failed", recomputeFailed, "red", health(recomputeFailed, 0), nil),
			}),
			node("matching.worker", "admin.monitoring.node.affinity.worker", "ssid_chart", "worker", "blue", []dto.AdminMonitoringMetric{
				metric("affinity-updates", "admin.monitoring.metric.affinity.updates", m.nodes["matching.rates"], "blue", "ok", nil),
			}),
			node("matching.read", "admin.monitoring.node.discovery.read.model", "travel_explore", "readModel", "green", []dto.AdminMonitoringMetric{
				metric("visible-scores", "admin.monitoring.metric.visible.scores", rates, "green", "ok", nil),
			}),
		},
		[]dto.AdminMonitoringEdge{
			edge("matching.rates", "matching.queue", "admin.monitoring.edge.recompute", "gold", rates),
			edge("matching.queue", "matching.worker", "admin.monitoring.edge.worker.pickup", "blue", recomputeRunning),
			edge("matching.worker", "matching.read", "admin.monitoring.edge.read.model", "green", rates),
		})
}

func (m monitoring) chatCategory() {
	outboxPending := m.nodes["queues.outbox.pending"]
	messages := m.events["chat.message.sent"]
	state := health(m.alerts["chat"], outboxPending)
	if !m.include("chat", state) {
		return
	}
	m.category("chat", "admin.monitoring.category.chat", "admin.monitoring.category.chat.summary", "forum", "blue", state, max(m.categories["chat"], messages),
		[]dto.AdminMonitoringNode{
			node("chat.ui", "admin.monitoring.node.chat.ui", "chat", "source", "blue", []dto.AdminMonitoringMetric{
				metric("messages", "admin.monitoring.metric.messages", messages, "blue", "ok", nil),
			}),
			node("chat.stream", "admin.monitoring.node.chat.stream", "stream", "writeModel", "green", []dto.AdminMonitoringMetric{
				metric("stream-events", "admin.monitoring.metric.stream.events", m.nodes["chat.messages"], "green", "ok", nil),
			}),
			node("chat.attachments", "admin.monitoring.node.attachment.lifecycle", "attachment", "storage", "gold", []dto.AdminMonitoringMetric{
				metric("attachment-checks", "admin.monitoring.metric.attachment.checks", m.events["chat.attachment.checked"], "gold", "ok", nil),
			}),
			node("chat.outbox", "admin.monitoring.node.notification.outbox", "outbox", "outbox", "purple", []dto.AdminMonitoringMetric{
				metric("push-pending", "admin.monitoring.metric.outbox.pending", outboxPending, "purple", health(0, outboxPending), nil),
			}),
		},
		[]dto.AdminMonitoringEdge{
			edge("chat.ui", "chat.stream", "admin.monitoring.edge.write.path", "blue", messages),
			edge("chat.stream", "chat.attachments", "admin.monitoring.edge.attachment.lifecycle", "gold", m.events["chat.attachment.checked"]),
			edge("chat.stream", "chat.outbox", "admin.monitoring.edge.push.intent", "purple", outboxPending),
		})
}

func (m monitoring) notificationsCategory() {
	outboxPending := m.nodes["queues.outbox.pending"]
	outboxRunning := m.nodes["queues.outbox.running"]
	outboxFailed := m.nodes["queues.outbox.failed"]
	outboxSent := m.nodes["queues.outbox.sent"]
	state := health(outboxFailed, outboxPending)
	if !m.include("notifications", state) {
		return
	}
	m.category("notifications", "admin.monitoring.category.notifications", "admin.monitoring.category.notifications.summary", "notifications_active", "red", state, max(m.categories["notifications"], outboxPending+outboxRunning+outboxFailed),
		[]dto.AdminMonitoringNode{
			node("notifications.intent", "admin.monitoring.node.notification.intent", "edit_notifications", "source", "blue", []dto.AdminMonitoringMetric{
				metric("intents", "admin.monitoring.metric.notification.intents", m.nodes["notifications.outbox"], "blue", "ok", nil),
			}),
			node("notifications.outbox", "admin.monitoring.node.notification.outbox", "outbox", "outbox", "purple", []dto.AdminMonitoringMetric{
				metric("outbox-pending", "admin.monitoring.metric.outbox.pending", outboxPending, "purple", health(0, outboxPending), nil),
				metric("outbox-running", "admin.monitoring.metric.outbox.running", outboxRunning, "blue", "ok", nil),
				metric("outbox-failed", "admin.monitoring.metric.outbox.failed", outboxFailed, "red", health(outboxFailed, 0), nil),
			}),
			node("notifications.firebase", "admin.monitoring.node.firebase", "cloud_upload", "external", "gold", []dto.AdminMonitoringMetric{
				metric("sent", "admin.monitoring.metric.outbox.sent", outboxSent, "green", "ok", nil),
			}),
			node("notifications.tokens", "admin.monitoring.node.device.tokens", "phonelink_ring", "storage", "green", []dto.AdminMonitoringMetric{
				metric("token-cleanup", "admin.monitoring.metric.token.cleanup", m.events["notification.tokens.removed"], "green", "ok", nil),
			}),
		},
		[]dto.AdminMonitoringEdge{
			edge("notifications.intent", "notifications.outbox", "admin.monitoring.edge.outbox.persist", "purple", outboxPending),
			edge("notifications.outbox", "notifications.firebase", "admin.monitoring.edge.firebase.batch", "gold", outboxRunning+outboxSent),
			edge("notifications.firebase", "notifications.tokens", "admin.monitoring.edge.token.cleanup", "green", m.events["notification.tokens.removed"]),
		})
}

func (m monitoring) jobsCategory() {
	configChanges := m.events["admin.params.changed"] + m.events["jobs.config.saved"] + m.events["admin.notification.rule.changed"]
	adminChanges := configChanges + m.events["admin.user.blocked"] + m.events["admin.user.unblocked"]
	scheduledTriggers := m.events["jobs.run.started"]
	terminalRuns := m.events["jobs.run.completed"] + m.events["jobs.run.failed"] + m.events["jobs.run.skipped"]
	state := health(m.alerts["jobs"], 0)
	if !m.include("jobs", state) {
		return
	}
	m.category("jobs", "admin.monitoring.category.jobs", "admin.monitoring.category.jobs.summary", "pending_actions", "slate", state, max(m.categories["jobs"], adminChanges),
		[]dto.AdminMonitoringNode{
			node("jobs.admin", "admin.monitoring.node.admin.ui", "admin_panel_settings", "source", "slate", []dto.AdminMonitoringMetric{
				metric("admin-changes", "admin.monitoring.metric.admin.changes", adminChanges, "slate", "ok", nil),
			}),
			node("jobs.config", "admin.monitoring.node.job.config", "tune", "writeModel", "blue", []dto.AdminMonitoringMetric{
				metric("config-changes", "admin.monitoring.metric.config.changes", configChanges, "blue", "ok", nil),
			}),
			node("jobs.scheduler", "admin.monitoring.node.scheduler", "schedule", "worker", "gold", []dto.AdminMonitoringMetric{
				metric("scheduled-triggers", "admin.monitoring.metric.scheduled.triggers", scheduledTriggers, "gold", "ok", nil),
			}),
			node("jobs.audit", "admin.monitoring.node.audit.trail", "history", "storage", "green", []dto.AdminMonitoringMetric{
				metric("audit-events", "admin.monitoring.metric.audit.events", terminalRuns, "green", "ok", nil),
			}),
		},
		[]dto.AdminMonitoringEdge{
			edge("jobs.admin", "jobs.config", "admin.monitoring.edge.config.write", "blue", configChanges),
			edge("jobs.config", "jobs.scheduler", "admin.monitoring.edge.worker.pickup", "gold", scheduledTriggers),
			edge("jobs.scheduler", "jobs.audit", "admin.monitoring.edge.audit", "green", terminalRuns),
		})
}
