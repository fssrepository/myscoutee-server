package service

import (
	"maps"
	"testing"

	"github.com/fssrepository/myscoutee-base/server/go/domain/notifications/document"
)

func TestProcessRules(t *testing.T) {
	rule := func(key string, enabled bool, current, last string) document.NotificationRuleConfig {
		return document.NotificationRuleConfig{RuleKey: key, Enabled: &enabled, TriggerKind: "scheduled_process", RunState: &document.RunState{CurrentStatus: current, LastRunStatus: last}}
	}
	rules := []document.NotificationRuleConfig{
		rule("ready", true, "idle", ""), rule("suspended", false, "suspended", ""),
		rule("running", true, "running", ""), rule("failed", true, "completed", "failed"),
		rule("missed", true, "completed", "skipped"), {RuleKey: "event", TriggerKind: "event"},
	}
	failed, counts := processRules(rules, " failed ")
	if !maps.Equal(counts, map[string]int{"all": 5, "active": 2, "suspended": 1, "running": 1, "failed": 2}) ||
		len(failed) != 2 || failed[0].RuleKey != "failed" || failed[1].RuleKey != "missed" {
		t.Fatalf("unexpected totals %v or failed jobs %v", counts, failed)
	}
	if all, _ := processRules(rules, "all"); len(all) != len(rules) {
		t.Fatal("missing event rule")
	}
}
