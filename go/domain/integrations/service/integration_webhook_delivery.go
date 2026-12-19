package service

import (
	"context"
	"errors"
	"time"

	changes "github.com/fssrepository/myscoutee-base/server/go/common/config/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"github.com/fssrepository/myscoutee-base/server/go/domain/integrations/controller"
	"github.com/fssrepository/myscoutee-base/server/go/domain/integrations/document"
	"github.com/fssrepository/myscoutee-server/go/common/delivery"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
)

func RegisterWebhookRetries(worker *delivery.OutboundRetryWorker, stream *changes.Changes, w *controller.WebhookWorker) error {
	rows := w.Registry.DB.Collection(document.IntegrationWebhookDeliveryCollection)
	send := func(ctx context.Context, task *delivery.OutboundRetryTask) error {
		var d document.IntegrationWebhookDelivery
		err := rows.FindOne(ctx, bson.M{"_id": task.Request["deliveryId"]}).Decode(&d)
		if errors.Is(err, mongo.ErrNoDocuments) {
			return nil
		}
		if err != nil {
			return err
		}
		if d.Status == "SENT" {
			return nil
		}
		if d.Status == "FAILED" {
			return delivery.PermanentFailure
		}
		count := int32(task.AttemptCount - 1)
		d.AttemptCount = &count
		if err = w.Retry(ctx, &d); err != nil {
			return err
		}
		if d.LastError == "retry_worker_throttled" {
			return delivery.Deferred(time.Second)
		}
		if d.Status == "FAILED" {
			return delivery.PermanentFailure
		}
		if d.Status != "SENT" {
			return errors.New("delivery failed")
		}
		return nil
	}
	outcome := func(ctx context.Context, task *delivery.OutboundRetryTask) error {
		status := "RETRY"
		if task.Status == "completed" {
			status = "SENT"
		} else if task.Status == "failed" {
			status = "FAILED"
		}
		fields := bson.M{"status": status, "attemptCount": task.AttemptCount}
		update := bson.M{"$set": fields}
		if task.NextAttemptAt == nil {
			update["$unset"] = bson.M{"nextAttemptAtIso": ""}
		} else {
			fields["nextAttemptAtIso"] = util.ISO(*task.NextAttemptAt)
		}
		_, err := rows.UpdateOne(ctx, bson.M{"_id": task.Request["deliveryId"], "attemptCount": bson.M{"$lte": task.AttemptCount}}, update)
		return err
	}
	q, err := worker.Register(stream, w.Registry, "integrationWebhookRetries", "webhook-delivery", send, outcome)
	if err != nil {
		return err
	}
	w.Retain = func(ctx context.Context, id string, group *string, count int) error {
		key := ""
		if group != nil {
			key = *group
		}
		return q.Failed(ctx, id, bson.M{"deliveryId": id, "baseGroupId": key}, []delivery.JobRun{{RuleKey: controller.WebhookJob, GroupID: group}}, errors.New("webhook delivery failed"), time.Now(), count)
	}
	w.Watch(stream)
	return nil
}
