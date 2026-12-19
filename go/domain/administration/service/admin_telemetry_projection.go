package service

import (
	"cmp"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"github.com/fssrepository/myscoutee-base/server/go/domain/administration/api"
	"strconv"
	"strings"
	"time"
)

func readyMap[V any](m *map[string]V) map[string]V {
	if *m == nil {
		*m = make(map[string]V)
	}
	return *m
}

func (s *statsSnapshot) applyEvents(events []api.AdminTelemetryEvent, now time.Time) {
	readyMap(&s.Counters)
	readyMap(&s.Attention)
	readyMap(&s.TopCities)
	readyMap(&s.TopTopics)
	readyMap(&s.EventTypes)
	readyMap(&s.DailyActivity)
	readyMap(&s.DailyActiveUsers)
	readyMap(&s.ActiveUsers)
	readyMap(&s.UserFirstSeen)
	readyMap(&s.UserActivityCounts)
	readyMap(&s.DepartedUserDurationsDays)
	readyMap(&s.ProfileFillRates)
	readyMap(&s.KnownEvents)
	readyMap(&s.ActiveEvents)
	readyMap(&s.KnownAssets)
	readyMap(&s.ActiveAssets)
	s.GeneratedAtIso = util.ISO(now)
	s.Source = "http"
	for _, e := range events {
		key, domain := statsKey(e.EventKey), statsKey(e.Domain)
		if key == "" {
			continue
		}
		actor, entity := strings.TrimSpace(e.ActorUserID), strings.TrimSpace(e.EntityID)
		stamp := cmp.Or(strings.TrimSpace(e.OccurredAtISO), s.GeneratedAtIso)
		instant, err := time.Parse(time.RFC3339Nano, stamp)
		day := now.Format(time.DateOnly)
		if err == nil {
			day = instant.UTC().Format(time.DateOnly)
		}
		counts := s.DailyActivity[day]
		if counts == nil {
			counts = map[string]int64{}
			s.DailyActivity[day] = counts
		}
		n := int64(1)
		if e.Amount != nil {
			n = max(1, *e.Amount)
		}
		s.Counters[key] += n
		if actor != "" {
			if _, seen := s.UserFirstSeen[actor]; !seen {
				s.UserFirstSeen[actor] = stamp
			}
			s.ActiveUsers[actor] = stamp
			s.UserActivityCounts[actor] += n
			if s.DailyActiveUsers[day] == nil {
				s.DailyActiveUsers[day] = map[string]string{}
			}
			s.DailyActiveUsers[day][actor] = stamp
		}
		user := cmp.Or(entity, actor)
		switch key {
		case "profile.registered":
			counts["registrations"] += n
			if _, ok := s.UserFirstSeen[user]; !ok && user != "" {
				s.UserFirstSeen[user] = stamp
			}
		case "profile.deleted":
			if user != "" {
				start, parse := time.Parse(time.RFC3339Nano, cmp.Or(s.UserFirstSeen[user], s.ActiveUsers[user], stamp))
				days := int64(0)
				if parse == nil && err == nil && instant.After(start) {
					days = int64(instant.Sub(start) / (24 * time.Hour))
				}
				s.DepartedUserDurationsDays[user] = days
				delete(s.ActiveUsers, user)
			}
		case "rates.synced":
			counts["ratings"] += n
		case "chat.message.sent":
			counts["messages"] += n
		}
		switch domain {
		case "profiles":
			if fill, err := strconv.ParseInt(strings.TrimSpace(e.Tags["profileFillPercent"]), 10, 64); entity != "" && err == nil {
				s.ProfileFillRates[entity] = max(0, min(100, fill))
			}
		case "events":
			counts["events"] += n
			applyEntity(s.KnownEvents, s.ActiveEvents, entity, key, stamp)
			if v := strings.TrimSpace(e.Tags["eventType"]); v != "" {
				s.EventTypes[v] += n
			}
		case "assets":
			counts["assets"] += n
			applyEntity(s.KnownAssets, s.ActiveAssets, entity, key, stamp)
		}
		if strings.HasPrefix(key, "admin.user.block") || strings.HasPrefix(key, "report.") || strings.HasPrefix(key, "feedback.") || strings.HasSuffix(key, ".failed") {
			s.Attention[key] += n
			counts["moderation"] += n
		}
		if v := strings.TrimSpace(e.Tags["city"]); v != "" {
			s.TopCities[v] += n
		}
		if v := strings.TrimSpace(e.Tags["topic"]); v != "" {
			s.TopTopics[v] += n
		}
	}
	cutoff := now.AddDate(0, 0, -45).Format(time.DateOnly)
	trimActivity(s.DailyActivity, cutoff)
	trimActivity(s.DailyActiveUsers, cutoff)
	c := s.Counters
	positive := c["profile.registered"] + c["rates.synced"] + c["event.synced"] + c["event.members.changed"] + c["asset.saved"] + c["chat.message.sent"]
	score := max(35, min(100, 92+min(8, positive/25)-min(55, statsTotal(s.Attention)*5)))
	s.HealthScore = &score
	switch {
	case score >= 80:
		s.HealthLabelKey = "stats.health.good"
	case score >= 60:
		s.HealthLabelKey = "stats.health.watch"
	default:
		s.HealthLabelKey = "stats.health.risk"
	}
	s.HealthSummaryKey = "stats.health.summary"
}

func trimActivity[V any](history map[string]V, minDay string) {
	for k := range history {
		if k < minDay {
			if _, err := time.Parse(time.DateOnly, k); err == nil {
				delete(history, k)
			}
		}
	}
}
func applyEntity(known, active map[string]string, id, key, stamp string) {
	if id == "" {
		return
	}
	if strings.Contains(key, "deleted") || strings.Contains(key, "blocked") || strings.Contains(key, "inactive") {
		delete(active, id)
		return
	}
	known[id] = stamp
	active[id] = stamp
}

func (s *monitoringSnapshot) applyEvents(events []api.AdminTelemetryEvent, now time.Time) {
	readyMap(&s.Events)
	readyMap(&s.Categories)
	readyMap(&s.Nodes)
	readyMap(&s.Alerts)
	for _, e := range events {
		k := statsKey(e.EventKey)
		if k == "" {
			continue
		}
		n := int64(1)
		if e.Amount != nil {
			n = max(1, *e.Amount)
		}
		category := monitorCategory(k, statsKey(e.Domain))
		s.Events[k] += n
		s.Categories[category] += n
		s.Nodes[category+"."+monitorNode(category, k)] += n
		if strings.Contains(k, "failed") || strings.Contains(k, "blocked") || strings.Contains(k, "deleted") || strings.Contains(k, "purge") || strings.Contains(k, "reported") {
			s.Alerts[category] += n
		}
	}
	s.Generated = util.ISO(now)
	s.Source = "http"
	s.Health = "ok"
	for _, v := range s.Alerts {
		if v > 0 {
			s.Health = "watch"
			break
		}
	}
}
func monitorCategory(k, d string) string {
	switch {
	case strings.HasPrefix(k, "event.") || d == "events":
		return "events"
	case strings.HasPrefix(k, "asset.") || d == "assets":
		return "assets"
	case strings.HasPrefix(k, "rates.") || d == "matching":
		return "matching"
	case strings.HasPrefix(k, "chat.") || d == "chats":
		return "chat"
	case strings.HasPrefix(k, "notification.") || d == "notifications":
		return "notifications"
	case strings.HasPrefix(k, "profile.") || d == "profiles" || strings.HasPrefix(k, "admin.user."):
		return "users"
	case strings.HasPrefix(k, "admin.") || strings.HasPrefix(k, "job.") || strings.HasPrefix(k, "jobs.") || d == "jobs":
		return "jobs"
	}
	return cmp.Or(d, "system")
}
func monitorNode(category, k string) string {
	switch category {
	case "events":
		if strings.Contains(k, "member") || strings.Contains(k, "invite") {
			return "members"
		}
		return "lifecycle"
	case "assets":
		if strings.Contains(k, "request") {
			return "requests"
		}
	case "matching":
		return "rates"
	case "chat":
		if strings.Contains(k, "attachment") {
			return "attachments"
		}
		return "messages"
	case "notifications":
		return "outbox"
	case "jobs":
		if k == "admin.params.changed" || k == "admin.notification.rule.changed" || strings.HasSuffix(k, ".config.saved") {
			return "config"
		}
		if strings.HasPrefix(k, "jobs.run.") && k != "jobs.run.started" {
			return "audit"
		}
		return "scheduler"
	}
	return "writes"
}
