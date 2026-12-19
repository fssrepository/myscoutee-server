package service

import (
	"context"
	"strings"
	"time"

	"go.mongodb.org/mongo-driver/v2/bson"

	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"github.com/fssrepository/myscoutee-base/server/go/domain/administration/api"
	telemetry "github.com/fssrepository/myscoutee-base/server/go/domain/administration/service"
	"github.com/fssrepository/myscoutee-base/server/go/domain/notifications/document"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	catalog "github.com/fssrepository/myscoutee-server/go/domain/email/service"
)

type AdminNotifications struct {
	Registry *jobs.NotificationRuleRegistry
	Group    *string
}

func scheduledEventRule(key string) bool {
	switch key {
	case "event-random-groups", "event-auto-inviter", "event-tournament-review", "event-counter-expiry", "event-checkout-basket-purge":
		return true
	}
	return false
}

func (a AdminNotifications) Save(ctx context.Context, actor, filter string, rules []document.NotificationRuleConfig) (bson.M, int) {
	accepted, err := a.Registry.SaveRules(ctx, a.Group, rules, actor, scheduledEventRule)
	if err != nil {
		return nil, 503
	}
	if !accepted {
		return nil, 400
	}
	result, err := a.State(ctx, filter)
	if err != nil {
		return nil, 503
	}
	count := int64(len(rules))
	telemetry.Record(ctx, a.Registry.Redis, a.Registry.Demo, a.Group, api.AdminTelemetryEvent{
		EventKey: "jobs.config.saved", Domain: "jobs", ActorUserID: actor, Amount: &count,
	})
	return result, 200
}

func processStatus(rule *document.NotificationRuleConfig) string {
	current, last := "", ""
	if s := rule.RunState; s != nil {
		current = strings.ToLower(strings.TrimSpace(s.CurrentStatus))
		last = strings.ToLower(strings.TrimSpace(s.LastRunStatus))
	}
	if current == "running" {
		return "running"
	}
	if last == "" {
		last = current
	}
	switch last {
	case "failed", "error", "missed", "skipped":
		return "failed"
	}
	if rule.Enabled == nil || !*rule.Enabled || current == "suspended" {
		return "suspended"
	}
	return "ready"
}

func processRules(rules []document.NotificationRuleConfig, filter string) ([]*document.NotificationRuleConfig, map[string]int) {
	counts := map[string]int{"all": 0, "active": 0, "running": 0, "suspended": 0, "failed": 0}
	filter = strings.ToLower(strings.TrimSpace(filter))
	if _, ok := counts[filter]; !ok {
		filter = "all"
	}
	selected := make([]*document.NotificationRuleConfig, 0, len(rules))
	for i := range rules {
		rule := &rules[i]
		// The unfiltered view also contains event-driven rules. Counters only cover processes.
		if filter == "all" {
			selected = append(selected, rule)
		}
		if strings.TrimSpace(rule.TriggerKind) != "scheduled_process" {
			continue
		}
		counts["all"]++
		status := processStatus(rule)
		if status != "ready" {
			counts[status]++
		}
		active := rule.Enabled != nil && *rule.Enabled && status != "failed"
		if active {
			counts["active"]++
		}
		if filter == status || (filter == "active" && active) {
			selected = append(selected, rule)
		}
	}
	return selected, counts
}

func (a AdminNotifications) State(ctx context.Context, filter string) (bson.M, error) {
	rules, err := a.Registry.Rules(ctx, a.Group)
	if err != nil {
		return nil, err
	}
	selected, counts := processRules(rules, filter)
	result := make([]bson.M, 0, len(selected))
	for _, rule := range selected {
		dto, err := a.view(ctx, rule)
		if err != nil {
			return nil, err
		}
		result = append(result, dto)
	}
	templates, err := catalog.EnabledTemplates(ctx, a.Registry.DB, a.Group)
	if err != nil {
		return nil, err
	}
	return bson.M{"rules": result, "emailTemplates": templates, "filterCounts": counts, "updatedDate": util.ISO(time.Now())}, nil
}

func (a AdminNotifications) Runtime(ctx context.Context, key string) (bson.M, error) {
	job := jobs.JobRule{Registry: a.Registry, Group: a.Group, Key: strings.TrimSpace(key)}
	rule, err := job.Find(ctx)
	if err != nil || rule == nil {
		return nil, err
	}
	return a.view(ctx, rule)
}

func (a AdminNotifications) view(ctx context.Context, rule *document.NotificationRuleConfig) (bson.M, error) {
	tasks := []bson.M{}
	if rule.RuleKey == "scheduled-messages" {
		var err error
		tasks, err = catalog.RecentTaskResults(ctx, a.Registry.DB, a.Group)
		if err != nil {
			return nil, err
		}
	}
	manageable := strings.TrimSpace(rule.RuleKey) == "event-random-groups"
	if rule.AdminManageable != nil {
		manageable = *rule.AdminManageable
	}
	state := rule.RunState
	if state == nil {
		state = &document.RunState{}
	}
	pending := int32(0)
	if state.PendingCount != nil {
		pending = max(0, *state.PendingCount)
	}
	next := jobs.NextScheduledRunAtISO(rule, time.Now())
	if rule.Channels == nil {
		rule.Channels = &document.DeliveryChannels{}
	}
	if rule.Timing == nil {
		rule.Timing = &document.Timing{}
	}
	if rule.Message == nil {
		rule.Message = &document.MessageTemplate{}
	}
	if rule.ScheduleSlots == nil {
		rule.ScheduleSlots = []*document.ScheduleSlot{}
	}
	if rule.Parameters == nil {
		rule.Parameters = []document.ParameterField{}
	}
	for i := range rule.Parameters {
		if rule.Parameters[i].Options == nil {
			rule.Parameters[i].Options = []document.ParameterOption{}
		}
	}
	if rule.RunHistory == nil {
		rule.RunHistory = []document.RunHistoryEntry{}
	}
	return bson.M{
		"id": rule.ID, "ruleKey": rule.RuleKey, "label": rule.Label, "category": rule.Category,
		"description": rule.Description, "actionKey": rule.ActionKey, "triggerKind": rule.TriggerKind,
		"enabled": rule.Enabled, "manualRunEnabled": rule.ManualRunEnabled, "adminManageable": manageable,
		"priority": rule.Priority, "channels": rule.Channels, "timing": rule.Timing, "scheduleSlots": rule.ScheduleSlots,
		"parameters": rule.Parameters, "message": rule.Message,
		"runState": bson.M{
			"currentStatus": state.CurrentStatus, "progressPercent": state.ProgressPercent, "progressDetail": state.ProgressDetail,
			"startedAtIso": state.StartedAtISO, "finishedAtIso": state.FinishedAtISO, "durationMillis": state.DurationMillis,
			"lastRunAtIso": state.LastRunAtISO, "nextRunAtIso": next, "lastRunStatus": state.LastRunStatus,
			"lastRunDetail": state.LastRunDetail, "lastRunCount": state.LastRunCount, "lastRunUser": state.LastRunUser,
			"pendingCount": pending, "pendingCountUnit": state.PendingCountUnit, "pendingCountUpdatedAtIso": state.PendingCountUpdatedAtISO,
		},
		"runHistory": rule.RunHistory, "taskResults": tasks, "updatedDate": rule.UpdatedDate, "updatedUser": rule.UpdatedUser,
	}, nil
}
