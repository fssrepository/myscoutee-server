package service

import (
	"cmp"
	"context"
	"encoding/json"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/redis"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"github.com/fssrepository/myscoutee-base/server/go/domain/administration/api"
	profiles "github.com/fssrepository/myscoutee-server/go/domain/accounts/repository"
	affinity "github.com/fssrepository/myscoutee-server/go/domain/affinity/service"
	groups "github.com/fssrepository/myscoutee-server/go/domain/groups/api"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"slices"
	"strconv"
	"strings"
	"time"
)

type telemetryOwner struct{ collection, key, index string }

var statOwner = telemetryOwner{"adminStats", "statsKey", "admin_stats_key"}
var monitorOwner = telemetryOwner{"adminMonitoring", "monitoringKey", "admin_monitoring_key"}

func EnsureTelemetryIndexes(ctx context.Context, db *mongo.Database) error {
	for _, owner := range []telemetryOwner{statOwner, monitorOwner} {
		if _, err := db.Collection(owner.collection).Indexes().CreateOne(ctx, mongo.IndexModel{Keys: bson.D{{Key: owner.key, Value: 1}}, Options: options.Index().SetName(owner.index).SetUnique(true)}); err != nil {
			return err
		}
	}
	return nil
}
func (o telemetryOwner) offset(ctx context.Context, db *mongo.Database, key string) (string, error) {
	var result struct {
		Last string `bson:"lastTelemetryStreamId"`
	}
	err := db.Collection(o.collection).FindOne(ctx, bson.M{o.key: key}, options.FindOne().SetProjection(bson.M{"lastTelemetryStreamId": 1, "_id": 0})).Decode(&result)
	if err != nil && err != mongo.ErrNoDocuments {
		return "", err
	}
	return cmp.Or(result.Last, "0-0"), nil
}
func (o telemetryOwner) save(ctx context.Context, db *mongo.Database, key, expected string, fields any) error {
	filter := bson.M{o.key: key}
	if expected == "" {
		filter["lastTelemetryStreamId"] = bson.M{"$in": bson.A{nil, ""}}
	} else {
		filter["lastTelemetryStreamId"] = expected
	}
	// A concurrent commit changes the offset. The unique key turns a stale upsert into a retry.
	_, err := db.Collection(o.collection).UpdateOne(ctx, filter, bson.M{"$set": fields}, options.UpdateOne().SetUpsert(true))
	return err
}
func streamSequence(id string) (uint64, uint64) {
	a, b, _ := strings.Cut(id, "-")
	ts, _ := strconv.ParseUint(a, 10, 64)
	seq, _ := strconv.ParseUint(b, 10, 64)
	return ts, seq
}
func streamAfter(a, b string) bool {
	a1, a2 := streamSequence(a)
	b1, b2 := streamSequence(b)
	return a1 > b1 || a1 == b1 && a2 > b2
}
func initialOffset(ctx context.Context, db *mongo.Database, key string) (string, error) {
	first, err := statOwner.offset(ctx, db, key)
	if err != nil {
		return "", err
	}
	second, err := monitorOwner.offset(ctx, db, key)
	if err != nil {
		return "", err
	}
	if streamAfter(first, second) {
		return second, nil
	}
	return first, nil
}

type telemetryBatch struct {
	events []api.AdminTelemetryEvent
	ids    []string
}

func (b telemetryBatch) after(last string) []api.AdminTelemetryEvent {
	n := slices.IndexFunc(b.ids, func(id string) bool { return streamAfter(id, last) })
	if n < 0 {
		return nil
	}
	return b.events[n:]
}

// Resolve actors in one query for both projections. Malformed and excluded records still advance the cursor.
func scopedEvents(ctx context.Context, db *mongo.Database, key string, records []redis.StreamRecord, stats, monitor string) (telemetryBatch, error) {
	var b telemetryBatch
	actorIDs := map[string]bool{}
	for _, row := range records {
		if !streamAfter(row.ID, stats) && !streamAfter(row.ID, monitor) {
			continue
		}
		var e api.AdminTelemetryEvent
		if json.Unmarshal([]byte(row.Payload), &e) != nil || strings.TrimSpace(e.EventKey) == "" {
			continue
		}
		if actor := e.ActorUserID; actor != "" && (e.Domain != "jobs" || e.Tags["baseGroupId"] == "") {
			actorIDs[actor] = true
		}
		b.events = append(b.events, e)
		b.ids = append(b.ids, row.ID)
	}
	workspaces := map[string]string{}
	if len(actorIDs) > 0 {
		ids := make([]string, 0, len(actorIDs))
		for id := range actorIDs {
			ids = append(ids, id)
		}
		rows, err := store.Find[struct {
			ID    string `bson:"userId"`
			Group string `bson:"workspaceGroupId"`
		}](ctx, db.Collection("users"), bson.M{"userId": bson.M{"$in": ids}}, options.Find().SetProjection(bson.M{"userId": 1, "workspaceGroupId": 1, "_id": 0}))
		if err != nil {
			return b, err
		}
		for _, row := range rows {
			workspaces[row.ID] = row.Group
		}
	}
	n := 0
	for i, e := range b.events {
		workspace := workspaces[e.ActorUserID]
		if workspace != "" && e.Domain != "jobs" && !slices.Contains(groups.BaseIDs, workspace) {
			continue
		}
		if cmp.Or(e.Tags["baseGroupId"], workspace, "global") != key {
			continue
		}
		b.events[n] = e
		b.ids[n] = b.ids[i]
		n++
	}
	return telemetryBatch{b.events[:n], b.ids[:n]}, nil
}

func applyTelemetry(ctx context.Context, db *mongo.Database, group *string, records []redis.StreamRecord, derived bool, communityLabel string) error {
	key := snapshotKey(group)
	now := time.Now().UTC()
	hasProfiles, err := profiles.HasAdminProfiles(ctx, db, group)
	if err != nil {
		return err
	}
	if len(records) == 0 && !derived && !hasProfiles {
		return nil
	}
	var s statsSnapshot
	var m monitoringSnapshot
	if derived || len(records) > 0 {
		err = db.Collection(statOwner.collection).FindOne(ctx, bson.M{statOwner.key: key}).Decode(&s)
		if err != nil && err != mongo.ErrNoDocuments {
			return err
		}
		s.StatsKey = key
	}
	if hasProfiles || len(records) > 0 {
		err = db.Collection(monitorOwner.collection).FindOne(ctx, bson.M{monitorOwner.key: key}).Decode(&m)
		if err != nil && err != mongo.ErrNoDocuments {
			return err
		}
	}
	oldStats, oldMonitor := s.LastTelemetryStreamId, m.LastTelemetryStreamID
	if len(records) > 0 {
		batch, err := scopedEvents(ctx, db, key, records, oldStats, oldMonitor)
		if err != nil {
			return err
		}
		last := records[len(records)-1].ID
		if streamAfter(last, oldStats) {
			s.applyEvents(batch.after(oldStats), now)
			s.LastTelemetryStreamId = last
		}
		if streamAfter(last, oldMonitor) {
			m.applyEvents(batch.after(oldMonitor), now)
			m.LastTelemetryStreamID = last
		}
	}
	if derived {
		p, err := profiles.ReadProfileStatistics(ctx, db, group)
		if err != nil {
			return err
		}
		graph, err := affinity.RefreshGraph(ctx, db, &p, s.DailyGraphActivity, now, communityLabel)
		if err != nil {
			return err
		}
		s.GraphHealthScore = &graph.Health
		s.GraphHealthLabelKey = graph.Label
		s.GraphInsightKey = graph.Insight
		s.GraphMetrics = graph.Metrics
		s.GraphBridgeUsers = graph.Bridges
		s.GraphCommunities = graph.Communities
		s.GraphSignals = graph.Signals
		s.DailyGraphActivity = graph.Daily
		s.ProfileStatusCounts = p.Status
		s.ProfileVisibilityCounts = p.Visibility
		s.ActiveProfileUsers = p.Active
		s.ActiveProfileGenders = p.Genders
		s.GeneratedAtIso = util.ISO(now)
		s.LastTelemetryStreamId = cmp.Or(s.LastTelemetryStreamId, "0-0")
		s.Source = cmp.Or(s.Source, "http")
		if s.HealthScore == nil {
			good := int64(100)
			s.HealthScore = &good
			s.HealthLabelKey = "stats.health.good"
			s.HealthSummaryKey = "stats.health.summary"
		}
	}
	if derived || oldStats != s.LastTelemetryStreamId {
		if err := statOwner.save(ctx, db, key, oldStats, &s); err != nil {
			return err
		}
	}
	changed := false
	if hasProfiles {
		changed, err = m.refreshQueues(ctx, db, group)
		if err != nil {
			return err
		}
		if changed {
			m.Generated = util.ISO(now)
			m.Source = cmp.Or(m.Source, "http")
			m.Health = cmp.Or(m.Health, "ok")
			m.LastTelemetryStreamID = cmp.Or(m.LastTelemetryStreamID, "0-0")
		}
	}
	if changed || oldMonitor != m.LastTelemetryStreamID {
		if err := monitorOwner.save(ctx, db, key, oldMonitor, &m); err != nil {
			return err
		}
	}
	if hasProfiles {
		return m.syncProfiles(ctx, db, group)
	}
	return nil
}
