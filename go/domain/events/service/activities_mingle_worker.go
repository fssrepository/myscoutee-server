package service

import (
	"context"
	changes "github.com/fssrepository/myscoutee-base/server/go/common/config/mongo"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"log"
	"time"
)

func (s EventScheduler) WatchMingle(stream *changes.Changes, registry *jobs.NotificationRuleRegistry, outbox jobs.Outbox) {
	stream.Watch(changes.Subscription{Name: "mingle-phase", Collections: []string{mingleSessions}, Fields: []string{"status", "phaseEndsAtIso"}, Run: func(ctx context.Context) (time.Time, error) {
		return s.RunMingle(ctx, registry, outbox)
	}})
}

func timedMingle(end bson.M) bson.M {
	return bson.M{"status": bson.M{"$in": bson.A{"ROUND", "BREAK"}}, "phaseEndsAtIso": end}
}

func mingleDeadline(ctx context.Context, db *mongo.Database) (time.Time, error) {
	row, err := store.One[bson.M](db.Collection(mingleSessions).FindOne(ctx, timedMingle(bson.M{"$ne": nil}), options.FindOne().SetProjection(bson.M{"phaseEndsAtIso": 1}).SetSort(bson.D{{Key: "phaseEndsAtIso", Value: 1}})))
	if err != nil || row == nil {
		return time.Time{}, err
	}
	end := util.ParseInstant(memberText(*row, "phaseEndsAtIso"))
	if end == nil {
		return time.Time{}, nil
	}
	return *end, nil
}

func (s EventScheduler) RunMingle(ctx context.Context, registry *jobs.NotificationRuleRegistry, outbox jobs.Outbox) (time.Time, error) {
	next, err := mingleDeadline(ctx, registry.DB)
	if err != nil || next.IsZero() {
		return next, err
	}
	if !next.After(time.Now()) {
		err = runScheduledGroups(ctx, registry, outbox, "event-mingle-advance", "Unable to advance Mingle sessions.", func(group *string, scoped jobs.Outbox) error {
			return s.advanceMingleGroup(ctx, scoped, group)
		})
		if err != nil {
			return time.Time{}, err
		}
		next, err = mingleDeadline(ctx, registry.DB)
	}
	if retry := time.Now().Add(5 * time.Second); !next.IsZero() && next.Before(retry) {
		next = retry
	}
	return next, err
}

func (s EventScheduler) advanceMingleGroup(ctx context.Context, outbox jobs.Outbox, group *string) error {
	db := outbox.DB
	scope, err := eventOwned(ctx, db, group, outbox.Routing, "eventId")
	if err != nil {
		return err
	}
	now := time.Now()
	pipeline := bson.A{bson.M{"$match": timedMingle(bson.M{"$lte": util.ISO(now)})}, bson.M{"$sort": bson.M{"phaseEndsAtIso": 1}}}
	pipeline = append(pipeline, scope...)
	pipeline = append(pipeline, bson.M{"$limit": 50}, bson.M{"$project": bson.M{"eventId": 1, "revision": 1}})
	cursor, err := db.Collection(mingleSessions).Aggregate(ctx, pipeline)
	if err != nil {
		return err
	}
	defer cursor.Close(ctx)
	for cursor.Next(ctx) {
		var session bson.M
		if err := cursor.Decode(&session); err != nil {
			return err
		}
		id := memberText(session, "eventId")
		rev := int32(accounts.Count(session["revision"]))
		if failure := s.advanceMingle(ctx, outbox, id, rev, now); failure != nil && failure.Code != "MINGLE_STATE_CHANGED" {
			log.Printf("Unable to advance Mingle session %q (%s)", id, failure.Code)
		}
	}
	return cursor.Err()
}

func (s EventScheduler) advanceMingle(ctx context.Context, outbox jobs.Outbox, id string, revision int32, now time.Time) *MingleError {
	lock := eventJoinLock(id)
	lock.Lock()
	defer lock.Unlock()
	event, err := mingleEvent(ctx, outbox.DB, id)
	if err != nil {
		return mingleStorage()
	}
	_, failure := s.changeMingle(ctx, outbox.DB, outbox, event, id, "system", "advance", &revision, now, true)
	return failure
}
