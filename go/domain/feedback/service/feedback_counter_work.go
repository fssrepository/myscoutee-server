package service

import (
	"context"
	"errors"
	"log/slog"
	"strings"
	"time"

	changes "github.com/fssrepository/myscoutee-base/server/go/common/config/mongo"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"github.com/fssrepository/myscoutee-server/go/domain/accounts/repository"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

const states = "feedbackStates"

func EnsureFeedbackIndexes(ctx context.Context, db *mongo.Database) error {
	c := db.Collection(states)
	if _, err := c.UpdateMany(ctx, bson.M{"version": bson.M{"$exists": false}}, bson.M{"$set": bson.M{"version": int64(0)}}); err != nil {
		return err
	}
	_, err := c.Indexes().CreateMany(ctx, []mongo.IndexModel{
		{Keys: bson.D{{Key: "counterChangeId", Value: 1}}, Options: options.Index().SetSparse(true)},
		{Keys: bson.D{{Key: "syncKey", Value: 1}}, Options: options.Index().SetName("feedback_state_sync_key").SetUnique(true).SetSparse(true)},
		{Keys: bson.D{{Key: "viewerUserId", Value: 1}, {Key: "eventId", Value: 1}}, Options: options.Index().SetName("feedback_state_user_event").SetUnique(true)},
		{Keys: bson.D{{Key: "viewerUserId", Value: 1}, {Key: "updatedDate", Value: -1}}, Options: options.Index().SetName("feedback_state_user_updated")},
		{Keys: bson.D{{Key: "eventId", Value: 1}, {Key: "updatedDate", Value: -1}}, Options: options.Index().SetName("feedback_state_event_updated")},
		{Keys: bson.D{{Key: "removed", Value: 1}, {Key: "submittedAtIso", Value: 1}, {Key: "viewerUserId", Value: 1}, {Key: "eventId", Value: 1}}, Options: options.Index().SetName("feedback_state_qmau_window")},
	})
	if err != nil {
		return err
	}
	_, err = db.Collection("feedbackAnswers").Indexes().CreateMany(ctx, []mongo.IndexModel{
		{Keys: bson.D{{Key: "syncKey", Value: 1}}, Options: options.Index().SetName("feedback_answer_sync_key").SetUnique(true).SetSparse(true)},
		{Keys: bson.D{{Key: "viewerUserId", Value: 1}, {Key: "eventId", Value: 1}, {Key: "cardId", Value: 1}}, Options: options.Index().SetName("feedback_answer_user_event_card").SetUnique(true)},
		{Keys: bson.D{{Key: "viewerUserId", Value: 1}, {Key: "eventId", Value: 1}}, Options: options.Index().SetName("feedback_answer_user_event")},
		{Keys: bson.D{{Key: "viewerUserId", Value: 1}, {Key: "eventId", Value: 1}, {Key: "submittedAtIso", Value: -1}}, Options: options.Index().SetName("feedback_answer_user_event_submitted")},
		{Keys: bson.D{{Key: "eventId", Value: 1}, {Key: "submittedAtIso", Value: -1}}, Options: options.Index().SetName("feedback_answer_event_submitted")},
		{Keys: bson.D{{Key: "targetUserId", Value: 1}, {Key: "submittedAtIso", Value: -1}}, Options: options.Index().SetName("feedback_answer_target_user_submitted")},
	})
	if err != nil {
		return err
	}
	_, err = db.Collection(evaluations).Indexes().CreateMany(ctx, []mongo.IndexModel{
		{Keys: bson.D{{Key: "viewerAccountId", Value: 1}, {Key: "status", Value: 1}, {Key: "createdAtIso", Value: -1}, {Key: "_id", Value: 1}}, Options: options.Index().SetName("feedback_evaluation_viewer")},
		{Keys: bson.D{{Key: "providerAccountId", Value: 1}, {Key: "status", Value: 1}, {Key: "createdAtIso", Value: -1}, {Key: "_id", Value: 1}}, Options: options.Index().SetName("feedback_evaluation_provider")},
	})
	return err
}

func text(d bson.M, key string) string { s, _ := d[key].(string); return strings.TrimSpace(s) }
func prepareChange(fields, deltas bson.M) {
	if len(deltas) == 0 {
		return
	}
	id := strings.ReplaceAll(util.UUID(), "-", "")
	fields["counterChangeId"] = id
	fields["counterChange"] = bson.M{"id": id, "deltas": deltas}
}

func finishChange(ctx context.Context, db *mongo.Database, state bson.M) error {
	if state["counterChange"] == nil && state["counterChangeId"] == nil {
		return nil
	}
	change, ok := state["counterChange"].(bson.M)
	if !ok || text(state, "counterChangeId") != text(change, "id") {
		return errors.New("invalid feedback counter change")
	}
	if err := repository.ApplyFeedbackReceipt(ctx, db, change); err != nil {
		return err
	}
	_, err := db.Collection(states).UpdateOne(ctx, bson.M{"counterChangeId": change["id"]}, bson.M{"$unset": bson.M{"counterChange": "", "counterChangeId": ""}, "$inc": bson.M{"version": int64(1)}})
	return err
}

func WatchFeedbackCounters(stream *changes.Changes, db *mongo.Database) {
	stream.Watch(changes.Subscription{Name: "FeedbackCounterWork", Collections: []string{states}, Fields: []string{"counterChangeId"}, Run: func(ctx context.Context) (time.Time, error) {
		c := db.Collection(states)
		filter := bson.M{"counterChangeId": bson.M{"$exists": true}}
		pending, err := store.Find[bson.M](ctx, c, filter, options.Find().SetLimit(20).SetProjection(bson.M{"counterChangeId": 1, "counterChange": 1}))
		if err != nil {
			return time.Time{}, err
		}
		for _, row := range pending {
			if err := finishChange(ctx, db, row); err != nil {
				slog.Warn("Feedback counter command remains pending")
			}
		}
		if len(pending) > 0 {
			err = c.FindOne(ctx, filter, options.FindOne().SetProjection(bson.M{"_id": 1})).Err()
			if err == nil {
				return time.Now().Add(10 * time.Second), nil
			}
			if !errors.Is(err, mongo.ErrNoDocuments) {
				return time.Time{}, err
			}
		}
		return time.Time{}, nil
	}})
}

// Bring the local version forward after acknowledging an earlier write.
func finishPrevious(ctx context.Context, db *mongo.Database, row bson.M) error {
	if row["counterChange"] == nil {
		return nil
	}
	if err := finishChange(ctx, db, row); err != nil {
		return err
	}
	var version int64
	switch v := row["version"].(type) {
	case int64:
		version = v
	case int32:
		version = int64(v)
	}
	row["version"] = version + 1
	delete(row, "counterChange")
	delete(row, "counterChangeId")
	return nil
}
