package service

import (
	"context"
	"fmt"
	changes "github.com/fssrepository/myscoutee-base/server/go/common/config/mongo"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	notify "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/api"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	groups "github.com/fssrepository/myscoutee-server/go/domain/groups/api"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"time"
)

const closeRule = "community-voting-close"

func WatchVoting(stream *changes.Changes, registry *jobs.NotificationRuleRegistry, outbox jobs.Outbox) {
	outbox.Group = groups.BaseIDs[1]
	stream.Watch(changes.Subscription{Name: "community-voting", Collections: []string{announcements}, Fields: []string{"status", "voting", "deadlineIso", "closedAtIso", "closureNotifiedAtIso"}, Run: func(ctx context.Context) (time.Time, error) {
		wake, err := nextClosure(ctx, registry.DB)
		if err != nil || wake.IsZero() {
			return wake, err
		}
		configured, err := registry.ConfiguredGroups(ctx, closeRule)
		if err != nil {
			return time.Time{}, err
		}
		for _, job := range configured {
			if job.Group == nil || *job.Group != groups.BaseIDs[1] {
				continue
			}
			now := time.Now().UTC()
			run, err := job.Begin(ctx, jobs.ScheduledJob, "Closing community votes.", closeRule, now)
			if err != nil {
				return time.Time{}, err
			}
			if run == nil {
				continue
			}
			n, err := CloseDueVotes(ctx, registry.DB, now, outbox)
			if err != nil {
				_, _ = run.Finish(ctx, 0, "failed", "Unable to close community votes.")
				return time.Time{}, err
			}
			if _, err = run.Finish(ctx, n, "completed", "Community votes processed."); err != nil {
				return time.Time{}, err
			}
		}
		return nextClosure(ctx, registry.DB)
	}})
}
func voteFilter() bson.M {
	return bson.M{"status": "published", "voting": true, "closureNotifiedAtIso": nil}
}
func nextClosure(ctx context.Context, db *mongo.Database) (time.Time, error) {
	due := bson.M{"$cond": bson.A{bson.M{"$ne": bson.A{bson.M{"$ifNull": bson.A{"$closedAtIso", nil}}, nil}}, "1970-01-01T00:00:00Z", "$deadlineIso"}}
	cursor, err := db.Collection(announcements).Aggregate(ctx, bson.A{bson.M{"$match": voteFilter()}, bson.M{"$project": bson.M{"_id": 0, "due": due}}, bson.M{"$sort": bson.M{"due": 1}}, bson.M{"$limit": 1}})
	if err != nil {
		return time.Time{}, err
	}
	defer cursor.Close(ctx)
	if !cursor.Next(ctx) {
		return time.Time{}, cursor.Err()
	}
	var row bson.M
	if err := cursor.Decode(&row); err != nil {
		return time.Time{}, err
	}
	at := util.ParseExactInstant(text(row, "due"))
	if at == nil {
		return time.Time{}, fmt.Errorf("invalid vote deadline")
	}
	retry := time.Now().Add(time.Minute)
	if at.After(retry) {
		return *at, nil
	}
	return retry, nil
}
func CloseDueVotes(ctx context.Context, db *mongo.Database, now time.Time, outbox notify.NotificationDelivery) (int, error) {
	cutoff := now.UTC().Format(taskDate)
	filter := voteFilter()
	filter["$or"] = bson.A{bson.M{"deadlineIso": bson.M{"$lte": cutoff}}, bson.M{"closedAtIso": bson.M{"$ne": nil}}}
	cursor, err := db.Collection(announcements).Find(ctx, filter, options.Find().SetSort(bson.D{{Key: "_id", Value: 1}}).SetBatchSize(100))
	if err != nil {
		return 0, err
	}
	defer cursor.Close(ctx)
	// Inactive groups do not consume the 100 eligible places in one run.
	var due []bson.M
	for len(due) < 100 {
		var batch []bson.M
		var ids []store.MongoID
		for len(batch) < 100 && cursor.Next(ctx) {
			var row bson.M
			if err := cursor.Decode(&row); err != nil {
				return 0, err
			}
			batch = append(batch, row)
			ids = append(ids, store.MongoID(text(row, "communityId")))
		}
		if cursor.Err() != nil {
			return 0, cursor.Err()
		}
		if len(batch) == 0 {
			break
		}
		active, err := store.Find[bson.M](ctx, db.Collection("communityGroups"), bson.M{"_id": bson.M{"$in": ids, "$ne": groups.BaseIDs[1]}, "groupType": "community", "lifecycleStatus": bson.M{"$nin": bson.A{"deleted", "under-review"}}}, options.Find().SetProjection(bson.M{"_id": 1}))
		if err != nil {
			return 0, err
		}
		eligible := map[string]bool{}
		for _, g := range active {
			eligible[documentID(g)] = true
		}
		for _, row := range batch {
			if eligible[text(row, "communityId")] {
				due = append(due, row)
				if len(due) == 100 {
					break
				}
			}
		}
		if len(batch) < 100 {
			break
		}
	}
	rosters := map[string]audience{}
	for _, row := range due {
		group := text(row, "communityId")
		roster, ok := rosters[group]
		if !ok {
			roster, err = loadAudience(ctx, db, group)
			if err != nil {
				return 0, err
			}
			rosters[group] = roster
		}
		if _, status := closeAnnouncement(ctx, db, outbox, roster, row, closeRule, cutoff); status != 200 {
			return 0, fmt.Errorf("cannot close vote: %d", status)
		}
	}
	return len(due), nil
}
