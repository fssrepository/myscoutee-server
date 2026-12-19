package service

import (
	"context"
	"errors"
	"time"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	changes "github.com/fssrepository/myscoutee-base/server/go/common/config/mongo"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"github.com/fssrepository/myscoutee-base/server/go/domain/media/document"
	media "github.com/fssrepository/myscoutee-base/server/go/domain/media/service"
	"github.com/fssrepository/myscoutee-server/go/common/delivery"
)

type deletionRetries struct {
	media.MediaDeletionProcessor
	queue *delivery.OutboundRetryQueue
}

func RegisterRetries(worker *delivery.OutboundRetryWorker, stream *changes.Changes, deletions media.MediaDeletionWorker) error {
	retries := &deletionRetries{MediaDeletionProcessor: deletions.MediaDeletionProcessor}
	queue, err := worker.Register(stream, deletions.Registry, "mediaDeletionRetries", media.DeletionJob, retries.retry, retries.outcome)
	if err != nil {
		return err
	}
	retries.queue = queue
	stream.Watch(changes.Subscription{Name: "media-deletion-failure-handoff", Collections: []string{document.MediaDeletions}, Fields: []string{"status", "nextAttemptAt"}, Run: retries.handoffFailures})
	return nil
}

func (d *deletionRetries) retry(ctx context.Context, task *delivery.OutboundRetryTask) error {
	group, _ := task.Request["baseGroupId"].(string)
	var scope *string
	if group != "" {
		scope = &group
	}
	batch, _ := task.Request["batch"].(string)
	if batch == "" {
		return delivery.PermanentFailure
	}
	if _, err := d.Process(ctx, scope, time.Now(), batch, ""); err != nil {
		return err
	}
	remaining, err := store.Find[document.MediaDeletion](ctx, d.DB.Collection(document.MediaDeletions), bson.M{"retryTaskId": batch})
	if err != nil {
		return err
	}
	for _, item := range remaining {
		if item.Status == "retry" || item.Status == "processing" {
			return errors.New("media deletion incomplete")
		}
	}
	for _, item := range remaining {
		if item.Status == "failed" {
			return delivery.PermanentFailure
		}
	}
	return nil
}

func (d *deletionRetries) outcome(ctx context.Context, task *delivery.OutboundRetryTask) error {
	if task.Status != "failed" {
		return nil
	}
	batch, _ := task.Request["batch"].(string)
	if batch == "" {
		return delivery.PermanentFailure
	}
	_, err := d.DB.Collection(document.MediaDeletions).UpdateMany(ctx, bson.M{"retryTaskId": batch, "status": bson.M{"$in": bson.A{"retry", "processing"}}},
		bson.M{"$set": bson.M{"status": "failed", "lastError": task.LastError}, "$unset": bson.M{"nextAttemptAt": "", "claim": ""}})
	return err
}

func (d *deletionRetries) handoffFailures(ctx context.Context) (time.Time, error) {
	now := time.Now()
	c := d.DB.Collection(document.MediaDeletions)
	if _, err := c.UpdateMany(ctx, bson.M{"status": "processing", "nextAttemptAt": bson.M{"$lte": now}, "attempts": bson.M{"$lt": media.MaxDeletionAttempts}},
		bson.M{"$set": bson.M{"status": "retry", "lastError": "OutcomeUnknown"}, "$unset": bson.M{"claim": ""}}); err != nil {
		return time.Time{}, err
	}
	if _, err := c.UpdateMany(ctx, bson.M{"status": bson.M{"$in": bson.A{"retry", "processing"}}, "nextAttemptAt": bson.M{"$lte": now}, "attempts": bson.M{"$gte": media.MaxDeletionAttempts}},
		bson.M{"$set": bson.M{"status": "failed", "lastError": "OutcomeUnknown"}, "$unset": bson.M{"claim": "", "nextAttemptAt": ""}}); err != nil {
		return time.Time{}, err
	}
	failed, err := store.Find[document.MediaDeletion](ctx, c, bson.M{"status": "retry"}, options.Find().SetLimit(media.DeletionBatchSize))
	if err != nil {
		return time.Time{}, err
	}
	batches := map[string][]document.MediaDeletion{}
	for _, item := range failed {
		batch := item.RetryTaskID
		if batch == "" {
			batch = "legacy:" + item.ID + ":" + util.ISO(item.CreatedAt)
			if _, err := c.UpdateOne(ctx, bson.M{"_id": item.ID, "retryTaskId": nil}, bson.M{"$set": bson.M{"retryTaskId": batch}}); err != nil {
				return time.Time{}, err
			}
		}
		batches[batch] = append(batches[batch], item)
	}
	for batch, items := range batches {
		exists, err := d.queue.Contains(ctx, batch)
		if err != nil {
			return time.Time{}, err
		}
		if exists {
			continue
		}
		first := items[0]
		group := ""
		if first.BaseGroupID != nil {
			group = *first.BaseGroupID
		}
		jobs := []delivery.JobRun{}
		if first.RetryJobStartedAtISO != "" {
			jobs = append(jobs, delivery.JobRun{RuleKey: media.DeletionJob, GroupID: first.BaseGroupID, StartedAtISO: first.RetryJobStartedAtISO})
		}
		attempts := 1
		for _, item := range items {
			attempts = max(attempts, item.Attempts)
		}
		if err = d.queue.Failed(ctx, batch, bson.M{"batch": batch, "baseGroupId": group}, jobs, errors.New("media deletion failed"), now, attempts); err != nil {
			return time.Time{}, err
		}
	}
	next, err := store.One[document.MediaDeletion](c.FindOne(ctx, bson.M{"status": "processing"}, options.FindOne().SetSort(bson.D{{Key: "nextAttemptAt", Value: 1}})))
	if err != nil || next == nil || next.NextAttemptAt == nil {
		return time.Time{}, err
	}
	return *next.NextAttemptAt, nil
}
