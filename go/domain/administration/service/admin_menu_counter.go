package service

import (
	"context"
	profiles "github.com/fssrepository/myscoutee-server/go/domain/accounts/repository"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"math"
	"strings"
)

func failedStatus(s string) bool {
	s = strings.ToLower(s)
	return strings.Contains(s, "failed") || strings.Contains(s, "error") || strings.Contains(s, "missed") || strings.Contains(s, "timeout")
}
func (s *monitoringSnapshot) refreshQueues(ctx context.Context, db *mongo.Database, group *string) (bool, error) {
	rules, err := db.Collection("notificationRuleConfigs").Find(ctx, bson.M{"baseGroupId": group}, options.Find().SetProjection(bson.M{"_id": 0, "runState.currentStatus": 1, "runState.lastRunStatus": 1}))
	if err != nil {
		return false, err
	}
	defer rules.Close(ctx)
	next := map[string]int64{"queues.rules.failed": 0}
	for rules.Next(ctx) {
		r := rules.Current
		current, _ := r.Lookup("runState", "currentStatus").StringValueOK()
		last, _ := r.Lookup("runState", "lastRunStatus").StringValueOK()
		if failedStatus(current) || failedStatus(last) {
			next["queues.rules.failed"]++
		}
	}
	if err := rules.Err(); err != nil {
		return false, err
	}
	for _, q := range []struct {
		name, prefix string
		statuses     []string
	}{
		{"affinityRecomputeTasks", "queues.recompute.", []string{"pending", "running", "failed"}},
		{"notificationOutbox", "queues.outbox.", []string{"pending", "running", "failed", "sent"}},
	} {
		for _, status := range q.statuses {
			next[q.prefix+status] = 0
		}
		cursor, err := db.Collection(q.name).Aggregate(ctx, mongo.Pipeline{
			{{Key: "$match", Value: bson.M{"baseGroupId": group, "status": bson.M{"$in": q.statuses}}}},
			{{Key: "$group", Value: bson.M{"_id": "$status", "n": bson.M{"$sum": 1}}}},
		})
		if err != nil {
			return false, err
		}
		defer cursor.Close(ctx)
		for cursor.Next(ctx) {
			next[q.prefix+cursor.Current.Lookup("_id").StringValue()] = cursor.Current.Lookup("n").AsInt64()
		}
		if err := cursor.Err(); err != nil {
			return false, err
		}
	}
	changed := false
	readyMap(&s.Nodes)
	for k, n := range next {
		if old, ok := s.Nodes[k]; !ok || n != old {
			s.Nodes[k] = n
			changed = true
		}
	}
	return changed, nil
}
func (s *monitoringSnapshot) syncProfiles(ctx context.Context, db *mongo.Database, group *string) error {
	metrics := s.Nodes["queues.recompute.failed"] + s.Nodes["queues.outbox.failed"]
	for key, n := range s.Events {
		if failedStatus(key) {
			metrics += max(0, n)
		}
	}
	return profiles.RefreshAdminProfiles(ctx, db, group, int32(min(math.MaxInt32, s.Nodes["queues.rules.failed"])), int32(min(math.MaxInt32, metrics)))
}
