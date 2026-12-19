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
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"slices"
	"strconv"
	"strings"
	"time"
)

type statsSnapshot struct {
	StatsKey                  string                       `bson:"statsKey"`
	GeneratedAtIso            string                       `bson:"generatedAtIso"`
	ActiveProfileGenders      map[string]int64             `bson:"activeProfileGenders"`
	Source                    string                       `bson:"source"`
	HealthScore               *int64                       `bson:"healthScore"`
	HealthLabelKey            string                       `bson:"healthLabelKey"`
	HealthSummaryKey          string                       `bson:"healthSummaryKey"`
	LastTelemetryStreamId     string                       `bson:"lastTelemetryStreamId"`
	Counters                  map[string]int64             `bson:"counters"`
	Attention                 map[string]int64             `bson:"attention"`
	TopCities                 map[string]int64             `bson:"topCities"`
	TopTopics                 map[string]int64             `bson:"topTopics"`
	EventTypes                map[string]int64             `bson:"eventTypes"`
	ActivityMix               map[string]int64             `bson:"activityMix"`
	DailyActivity             map[string]map[string]int64  `bson:"dailyActivity"`
	DailyActiveUsers          map[string]map[string]string `bson:"dailyActiveUsers"`
	ActiveUsers               map[string]string            `bson:"activeUsers"`
	UserFirstSeen             map[string]string            `bson:"userFirstSeen"`
	UserActivityCounts        map[string]int64             `bson:"userActivityCounts"`
	DepartedUserDurationsDays map[string]int64             `bson:"departedUserDurationsDays"`
	ProfileFillRates          map[string]int64             `bson:"profileFillRates"`
	KnownEvents               map[string]string            `bson:"knownEvents"`
	ActiveEvents              map[string]string            `bson:"activeEvents"`
	KnownAssets               map[string]string            `bson:"knownAssets"`
	ActiveAssets              map[string]string            `bson:"activeAssets"`
	ProfileStatusCounts       map[string]int64             `bson:"profileStatusCounts"`
	ProfileVisibilityCounts   map[string]int64             `bson:"profileVisibilityCounts"`
	ActiveProfileUsers        map[string]string            `bson:"activeProfileUsers"`
	GraphHealthScore          *int64                       `bson:"graphHealthScore"`
	GraphHealthLabelKey       string                       `bson:"graphHealthLabelKey"`
	GraphInsightKey           string                       `bson:"graphInsightKey"`
	GraphMetrics              map[string]int64             `bson:"graphMetrics"`
	GraphBridgeUsers          map[string]int64             `bson:"graphBridgeUsers"`
	GraphCommunities          map[string]int64             `bson:"graphCommunities"`
	GraphSignals              map[string]int64             `bson:"graphSignals"`
	DailyGraphActivity        map[string]map[string]int64  `bson:"dailyGraphActivity"`
}

func StatsDashboard(ctx context.Context, db *mongo.Database, group *string, label func(string) string) (dto.AdminStatsDashboard, error) {
	s, err := store.One[statsSnapshot](db.Collection("adminStats").FindOne(ctx, bson.M{"statsKey": snapshotKey(group)}, options.FindOne().SetProjection(bson.M{"userFirstSeen": 0, "activityMix": 0, "activeProfileGenders": 0})))
	if err != nil {
		return dto.AdminStatsDashboard{}, err
	}
	if s == nil {
		s = &statsSnapshot{}
	}
	return s.dashboard(time.Now().UTC(), label), nil
}

func (s *statsSnapshot) dashboard(now time.Time, label func(string) string) dto.AdminStatsDashboard {
	counters := s.Counters
	triedUsers := int64(len(s.ActiveUsers))
	v := s.ProfileVisibilityCounts
	activeProfileCount := v["public"] + v["friends only"] + v["host only"]
	caption := strings.NewReplacer("{public}", strconv.FormatInt(v["public"], 10), "{friends}", strconv.FormatInt(v["friends only"], 10), "{host}", strconv.FormatInt(v["host only"], 10)).Replace(label("stats.kpi.profile.visibility.caption"))
	onboardingProfiles, inactiveProfiles := s.ProfileStatusCounts["onboarding"], s.ProfileStatusCounts["inactive"]
	knownProfiles := max(1, statsTotal(s.ProfileStatusCounts))
	var activeUsers7d, activeUsers30d, returningUsers int64
	week, month := now.AddDate(0, 0, -7), now.AddDate(0, 0, -30)
	for id := range s.ActiveProfileUsers {
		if s.UserActivityCounts[id] > 1 {
			returningUsers++
		}
		if seen, err := time.Parse(time.RFC3339Nano, strings.TrimSpace(s.ActiveUsers[id])); err == nil && !seen.Before(month) {
			activeUsers30d++
			if !seen.Before(week) {
				activeUsers7d++
			}
		}
	}
	newRegistrations := counters["profile.registered"]
	departedUsers := max(int64(len(s.DepartedUserDurationsDays)), counters["profile.deleted"])
	medianDaysBeforeDelete := medianDays(s.DepartedUserDurationsDays)
	n := int64(len(s.ProfileFillRates))
	averageProfileFill := (statsTotal(s.ProfileFillRates) + n/2) / max(1, n)
	activeEventCount, activeAssetCount := int64(len(s.ActiveEvents)), int64(len(s.ActiveAssets))
	eventCount, assetCount := max(activeEventCount, int64(len(s.KnownEvents))), max(activeAssetCount, int64(len(s.KnownAssets)))
	matchingOps := counters["rates.synced"]
	eventInteractions := counters["event.members.changed"] + counters["event.member.joined"] + counters["event.member.invited"] + counters["feedback.submitted"]
	assetInteractions := counters["asset.requests.changed"]
	activities := eventCount + assetCount + eventInteractions + assetInteractions
	communicationOps := counters["chat.message.sent"] + counters["admin.user.warned"]
	moderationOps := counters["feedback.submitted"] + counters["report.submitted"] + counters["admin.user.blocked"] + counters["admin.user.unblocked"]
	pressure := "slate"
	if len(s.Attention) > 0 {
		pressure = "red"
	}
	kpis := []dto.AdminStatsMetric{statMetric("active-profiles", "stats.kpi.active.profiles", activeProfileCount, "groups", "green", pct(activeProfileCount, knownProfiles)),
		statMetric("onboarding-users", "stats.kpi.onboarding.users", onboardingProfiles, "how_to_reg", "gold", pct(onboardingProfiles, knownProfiles)),
		statMetric("inactive-profiles", "stats.kpi.inactive.profiles", inactiveProfiles, "visibility_off", "slate", pct(inactiveProfiles, knownProfiles)),
		statMetric("active-users", "stats.kpi.active.users", activeUsers7d, "person", "blue", pct(activeUsers7d, max(1, triedUsers))),
		statMetric("returning-users", "stats.kpi.returning.users", returningUsers, "repeat", "purple", pct(returningUsers, max(1, triedUsers))),
		statMetric("departed-users", "stats.kpi.departed.users", departedUsers, "person_remove", "slate", pct(departedUsers, max(1, triedUsers+departedUsers))),
		statMetric("active-events", "stats.kpi.active.events", activeEventCount, "event_available", "green", pct(activeEventCount, 40)),
		statMetric("active-assets", "stats.kpi.active.assets", activeAssetCount, "inventory_2", "gold", pct(activeAssetCount, 40)),
		statMetric("moderation-pressure", "stats.kpi.moderation.pressure", moderationOps, "shield", pressure, pct(moderationOps, 80))}
	kpis[0].Caption = &caption
	segments := []dto.AdminStatsSegment{
		segment("community", "stats.segment.community", "person", triedUsers, []dto.AdminStatsBreakdownItem{
			statItem("profile.registered", "stats.event.profile.registered", newRegistrations, max(1, triedUsers), "person_add", "green"),
			statItem("profile.active", "stats.event.profile.active", activeProfileCount, knownProfiles, "groups", "green"),
			statItem("profile.onboarding", "stats.event.profile.onboarding", onboardingProfiles, knownProfiles, "how_to_reg", "gold"),
			statItem("profile.inactive", "stats.event.profile.inactive", inactiveProfiles, knownProfiles, "visibility_off", "slate"),
			statItem("active-users-7d", "stats.event.active.users.7d", activeUsers7d, triedUsers, "person", "blue"),
			statItem("active-users-30d", "stats.event.active.users.30d", activeUsers30d, triedUsers, "calendar_month", "green"),
			statItem("returning-users", "stats.event.returning.users", returningUsers, triedUsers, "repeat", "purple"),
			statItem("profile.deleted", "stats.event.profile.deleted", departedUsers, max(1, triedUsers+departedUsers), "person_remove", "slate"),
			statItem("deleted-median-days", "stats.event.deleted.median.days", medianDaysBeforeDelete, max(1, medianDaysBeforeDelete), "timer", "gold"),
			statItem("profile-fill-average", "stats.event.profile.fill.average", averageProfileFill, 100, "fact_check", "gold"),
			statItem("tried-users", "stats.event.tried.users", triedUsers, triedUsers, "group", "slate"),
		}),
		segment("matching", "stats.segment.matching", "hub", matchingOps, []dto.AdminStatsBreakdownItem{
			statItem("rates.synced", "stats.event.rates.synced", counters["rates.synced"], matchingOps, "star", "gold"),
		}),
		segment("activities", "stats.segment.activities", "event_available", activities, []dto.AdminStatsBreakdownItem{
			statItem("active-events", "stats.event.active.events", activeEventCount, activities, "event_available", "green"),
			statItem("all-events", "stats.event.all.events", eventCount, activities, "event", "blue"),
			statItem("active-assets", "stats.event.active.assets", activeAssetCount, activities, "inventory_2", "gold"),
			statItem("all-assets", "stats.event.all.assets", assetCount, activities, "category", "purple"),
			statItem("event.members.changed", "stats.event.event.members.changed", eventInteractions, eventInteractions+assetInteractions, "groups", "green"),
			statItem("asset.requests.changed", "stats.event.asset.requests.changed", counters["asset.requests.changed"], eventInteractions+assetInteractions, "handshake", "gold"),
		}),
		segment("communication", "stats.segment.communication", "chat", communicationOps, []dto.AdminStatsBreakdownItem{
			statItem("chat.message.sent", "stats.event.chat.message.sent", counters["chat.message.sent"], communicationOps, "forum", "blue"),
			statItem("admin.user.warned", "stats.event.admin.user.warned", counters["admin.user.warned"], communicationOps, "warning", "gold"),
		}),
		segment("moderation", "stats.segment.moderation", "shield", moderationOps, []dto.AdminStatsBreakdownItem{
			statItem("report.submitted", "stats.event.report.submitted", counters["report.submitted"], moderationOps, "report", "red"),
			statItem("feedback.submitted", "stats.feedback.submitted", counters["feedback.submitted"], moderationOps, "feedback", "purple"),
			statItem("admin.user.blocked", "stats.event.admin.user.blocked", counters["admin.user.blocked"], moderationOps, "block", "red"),
			statItem("admin.user.unblocked", "stats.event.admin.user.unblocked", counters["admin.user.unblocked"], moderationOps, "lock_open", "green"),
		})}
	mix := make([]dto.AdminStatsBreakdownItem, 0, len(segments))
	var total int64
	for _, seg := range segments {
		total += seg.Total
	}
	tones := []string{"blue", "purple", "green", "gold", "red"}
	for i, seg := range segments {
		mix = append(mix, statItem(seg.Key, seg.LabelKey, max(0, seg.Total), total, seg.Icon, tones[i]))
	}
	generated := strings.TrimSpace(s.GeneratedAtIso)
	if generated == "" {
		generated = util.ISO(now)
	}
	health := int64(100)
	if s.HealthScore != nil {
		health = *s.HealthScore
	}
	timeline, graphTimeline := s.timelines(now)
	return dto.AdminStatsDashboard{GeneratedAtIso: generated, Source: cmp.Or(strings.TrimSpace(s.Source), "http"), HealthScore: health, HealthLabelKey: cmp.Or(strings.TrimSpace(s.HealthLabelKey), "stats.health.good"), HealthSummaryKey: cmp.Or(strings.TrimSpace(s.HealthSummaryKey), "stats.health.summary"),
		Kpis: kpis, Segments: segments, Attention: []dto.AdminStatsBreakdownItem{}, TopCities: topItems(s.TopCities, "location_on", "blue", 6), TopTopics: topItems(s.TopTopics, "local_offer", "purple", 6), Timeline: timeline, EventTypes: topItems(s.EventTypes, "category", "green", 6), ActivityMix: mix, Graph: s.graph(graphTimeline, label)}
}

func (s *statsSnapshot) timelines(now time.Time) ([]dto.AdminStatsTimelinePoint, []dto.AdminStatsGraphTimelinePoint) {
	timeline := make([]dto.AdminStatsTimelinePoint, 14)
	graph := make([]dto.AdminStatsGraphTimelinePoint, 14)
	for i := range timeline {
		d := now.AddDate(0, 0, i-13)
		key, day := d.Format(time.DateOnly), d.Format("Jan 2")
		a, g := s.DailyActivity[key], s.DailyGraphActivity[key]
		timeline[i] = dto.AdminStatsTimelinePoint{DateKey: key, Label: day, Registrations: a["registrations"], ActiveUsers: int64(len(s.DailyActiveUsers[key])), Ratings: a["ratings"], Events: a["events"], Assets: a["assets"], Messages: a["messages"], Moderation: a["moderation"]}
		graph[i] = dto.AdminStatsGraphTimelinePoint{DateKey: key, Label: day, ActiveEdges: g["activeEdges"], NewEdges: g["newEdges"], RecurringEdges: g["recurringEdges"], WeakTies: g["weakTies"], BridgeUsers: g["bridgeUsers"], Communities: g["communities"], NetworkQuality: g["networkQuality"], ClusterQuality: g["clusterQuality"]}
	}
	return timeline, graph
}
func (s *statsSnapshot) graph(timeline []dto.AdminStatsGraphTimelinePoint, label func(string) string) dto.AdminStatsGraph {
	var graphHealth int64
	if s.GraphHealthScore != nil {
		graphHealth = max(0, min(100, *s.GraphHealthScore))
	}
	users := s.GraphMetrics["users"]
	edges := s.GraphMetrics["edges"]
	avgDegreeTenths := s.GraphMetrics["avg-degree-tenths"]
	communities := s.GraphMetrics["communities"]
	bridgeUsers := s.GraphMetrics["bridge-users"]
	networkQuality := s.GraphMetrics["network-quality"]
	clusterQuality := s.GraphMetrics["cluster-quality"]
	femaleToMaleAvgTenths := s.GraphMetrics["female-to-male-avg-tenths"]
	maleToFemaleAvgTenths := s.GraphMetrics["male-to-female-avg-tenths"]
	available := func(n int64) string {
		if n <= 0 {
			return label("stats.graph.value.unavailable")
		}
		return tenths(n)
	}
	metrics := []dto.AdminStatsMetric{graphMetric("graph-health", "stats.graph.metric.health", graphHealth, formatCount(graphHealth), "monitoring", "green", graphHealth),
		graphMetric("graph-users", "stats.graph.metric.users", users, formatCount(users), "person", "blue", pct(users, max(1, users))),
		graphMetric("graph-edges", "stats.graph.metric.edges", edges, formatCount(edges), "share", "purple", pct(edges, max(1, users*3))),
		graphMetric("graph-avg-degree", "stats.graph.metric.avg.degree", avgDegreeTenths, tenths(avgDegreeTenths), "hub", "gold", pct(avgDegreeTenths, 50)),
		graphMetric("graph-communities", "stats.graph.metric.communities", communities, formatCount(communities), "bubble_chart", "green", pct(communities, max(1, users/4))),
		graphMetric("graph-bridges", "stats.graph.metric.bridges", bridgeUsers, formatCount(bridgeUsers), "conversion_path", "red", pct(bridgeUsers, max(1, users/8))),
		graphMetric("graph-network-quality", "stats.graph.metric.network.quality", networkQuality, ratio(networkQuality), "ssid_chart", "blue", networkQuality),
		graphMetric("graph-cluster-quality", "stats.graph.metric.cluster.quality", clusterQuality, ratio(clusterQuality), "bubble_chart", "green", clusterQuality),
		graphMetric("gender-female-to-male", "stats.graph.metric.gender.female.to.male", femaleToMaleAvgTenths, available(femaleToMaleAvgTenths), "female", "purple", pct(femaleToMaleAvgTenths, 100)),
		graphMetric("gender-male-to-female", "stats.graph.metric.gender.male.to.female", maleToFemaleAvgTenths, available(maleToFemaleAvgTenths), "male", "gold", pct(maleToFemaleAvgTenths, 100)),
	}
	signals := s.GraphSignals
	items := []dto.AdminStatsBreakdownItem{}
	if len(signals) > 0 {
		items = []dto.AdminStatsBreakdownItem{statItem("reachability-2-hop", "stats.graph.signal.reachability", signals["reachability-2-hop"], 100, "travel_explore", "blue"),
			statItem("weak-tie-ratio", "stats.graph.signal.weak.ties", signals["weak-tie-ratio"], 100, "lan", "purple"),
			statItem("clustering", "stats.graph.signal.clustering", signals["clustering"], 100, "bubble_chart", "green"),
			statItem("recurring-edge-ratio", "stats.graph.signal.recurring", signals["recurring-edge-ratio"], 100, "repeat", "gold"),
			statItem("bridge-coverage", "stats.graph.signal.bridge.coverage", signals["bridge-coverage"], 100, "conversion_path", "red"),
			statItem("largest-community", "stats.graph.signal.largest.community", signals["largest-community"], 100, "groups", "slate"),
			statItem("network-quality", "stats.graph.signal.network.quality", signals["network-quality"], 100, "ssid_chart", "blue"),
			statItem("cluster-quality", "stats.graph.signal.cluster.quality", signals["cluster-quality"], 100, "bubble_chart", "green"),
		}
	}
	return dto.AdminStatsGraph{HealthScore: graphHealth, HealthLabelKey: cmp.Or(strings.TrimSpace(s.GraphHealthLabelKey), "stats.graph.health.cold"), InsightKey: cmp.Or(strings.TrimSpace(s.GraphInsightKey), "stats.graph.insight.cold"), Metrics: metrics, BridgeUsers: topItems(s.GraphBridgeUsers, "conversion_path", "red", 8), Communities: topItems(s.GraphCommunities, "bubble_chart", "green", 8), Signals: items, Timeline: timeline}
}
func statsTotal(m map[string]int64) int64 {
	var n int64
	for _, v := range m {
		n += v
	}
	return n
}
func medianDays(m map[string]int64) int64 {
	if len(m) == 0 {
		return 0
	}
	values := make([]int64, 0, len(m))
	for _, v := range m {
		values = append(values, v)
	}
	slices.Sort(values)
	mid := len(values) / 2
	if len(values)%2 == 1 {
		return values[mid]
	}
	return (values[mid-1] + values[mid] + 1) / 2
}
func pct(n, total int64) int64 { total = max(1, total); return max(0, min(100, (n*100+total/2)/total)) }
func tenths(n int64) string    { return fmt.Sprintf("%.1f", float64(n)/10) }
func ratio(n int64) string     { return strconv.FormatInt(n, 10) + "%" }
func formatCount(n int64) string {
	if n >= 1000000 {
		return tenths((n+50000)/100000) + "M"
	}
	if n >= 1000 {
		return tenths((n+50)/100) + "k"
	}
	return strconv.FormatInt(n, 10)
}
func graphMetric(key, label string, value int64, display, icon, tone string, percent int64) dto.AdminStatsMetric {
	return dto.AdminStatsMetric{Key: key, LabelKey: label, Value: value, ValueLabel: display, Icon: icon, Tone: tone, Percent: max(0, min(100, percent))}
}
func statMetric(key, label string, value int64, icon, tone string, percent int64) dto.AdminStatsMetric {
	return graphMetric(key, label, value, formatCount(value), icon, tone, percent)
}
func statItem(key, label string, value, total int64, icon, tone string) dto.AdminStatsBreakdownItem {
	return dto.AdminStatsBreakdownItem{Key: key, LabelKey: label, Value: value, Total: max(1, total), Icon: icon, Tone: tone}
}
func segment(key, label, icon string, total int64, items []dto.AdminStatsBreakdownItem) dto.AdminStatsSegment {
	return dto.AdminStatsSegment{Key: key, LabelKey: label, Icon: icon, Total: total, HealthPercent: pct(total, 120), SummaryKey: "stats.segment.summary", Items: items}
}
func statsKey(raw string) string {
	return strings.ReplaceAll(strings.ReplaceAll(strings.ToLower(strings.TrimSpace(raw)), " ", "-"), "_", "-")
}
func topItems(m map[string]int64, icon, tone string, limit int) []dto.AdminStatsBreakdownItem {
	var total int64
	keys := make([]string, 0, len(m))
	for key, n := range m {
		total += n
		keys = append(keys, key)
	}
	slices.SortFunc(keys, func(a, b string) int { return cmp.Or(cmp.Compare(m[b], m[a]), cmp.Compare(a, b)) })
	items := make([]dto.AdminStatsBreakdownItem, 0, min(len(keys), limit))
	for _, key := range keys[:cap(items)] {
		item := statItem(statsKey(key), "", m[key], total, icon, tone)
		item.Label = &key
		items = append(items, item)
	}
	return items
}
