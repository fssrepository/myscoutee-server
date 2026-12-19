package service

import (
	"context"
	"errors"
	"fmt"
	"time"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"github.com/fssrepository/myscoutee-base/server/go/domain/notifications/document"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
)

func RecordRetryOutcome(ctx context.Context, job jobs.JobRule, started string, attempt int, result, detail string) error {
	start := util.ParseExactInstant(started)
	if start == nil || attempt < 2 || attempt > 3 || result != "completed" && result != "retry" && result != "failed" {
		return errors.New("invalid retry outcome")
	}
	id := fmt.Sprintf("retry:%s:%d", started, attempt)
	status, count := "failed", 0
	if result == "completed" {
		status, count = "completed", 1
	}
	now := time.Now()
	history := bson.M{"id": id, "trigger": "scheduled", "runnerUser": "outbound-retry", "startedAtIso": started, "finishedAtIso": util.ISO(now), "durationMillis": max(int64(0), now.Sub(*start).Milliseconds()), "processedCount": count, "status": status, "detail": detail}
	c := job.Registry.DB.Collection(document.NotificationRuleConfigCollection)
	filter := bson.M{"baseGroupId": job.Group, "ruleKey": job.Key, "runHistory.id": bson.M{"$ne": id}}
	if _, err := c.UpdateOne(ctx, filter, bson.M{"$push": bson.M{"runHistory": bson.M{"$position": 0, "$slice": 12, "$each": bson.A{history}}}}); err != nil {
		return err
	}
	current := bson.M{"baseGroupId": job.Group, "ruleKey": job.Key, "runState.startedAtIso": started, "$or": bson.A{bson.M{"runState.lastRetryAttempt": bson.M{"$exists": false}}, bson.M{"runState.lastRetryAttempt": bson.M{"$lt": attempt}}}}
	fields := bson.M{"runState.lastRetryAttempt": attempt, "runState.currentStatus": status, "runState.lastRunStatus": status, "runState.lastRunDetail": detail, "runState.progressDetail": detail, "runState.finishedAtIso": util.ISO(now), "runState.progressPercent": 100}
	rule, err := store.One[document.NotificationRuleConfig](c.FindOneAndUpdate(ctx, current, bson.M{"$set": fields}, options.FindOneAndUpdate().SetReturnDocument(options.After)))
	if rule != nil {
		job.Registry.Broadcast(rule)
	}
	return err
}
