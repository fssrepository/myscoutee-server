package service

import (
	"context"
	"errors"
	"os"
	"strconv"
	"strings"
	"time"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	changes "github.com/fssrepository/myscoutee-base/server/go/common/config/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"github.com/fssrepository/myscoutee-base/server/go/domain/email/api"
	mail "github.com/fssrepository/myscoutee-base/server/go/domain/email/service"
	localization "github.com/fssrepository/myscoutee-base/server/go/domain/localization/service"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	platform "github.com/fssrepository/myscoutee-base/server/go/domain/platform/service"
)

const deliveryRule = "promotional-email-delivery"
const deliveryActor = "email-delivery"

func ensureEmailIndexes(ctx context.Context, db *mongo.Database) error {
	_, err := db.Collection("emailOutbox").Indexes().CreateMany(ctx, []mongo.IndexModel{
		{Keys: bson.D{{Key: "syncKey", Value: 1}}, Options: options.Index().SetName("email_outbox_sync_key").SetSparse(true).SetUnique(true)},
		{Keys: bson.D{{Key: "status", Value: 1}, {Key: "scheduledAt", Value: 1}}, Options: options.Index().SetName("email_outbox_status_schedule")},
		{Keys: bson.D{{Key: "userId", Value: 1}, {Key: "ruleKey", Value: 1}, {Key: "createdDate", Value: -1}}, Options: options.Index().SetName("email_outbox_user_rule_created")},
	})
	return err
}

func WatchDeliveries(stream *changes.Changes, registry *jobs.NotificationRuleRegistry, labels *localization.Cache) {
	if !strings.EqualFold(os.Getenv("EMAIL_ENABLED"), "true") {
		return
	}
	stream.Watch(changes.Subscription{Name: deliveryRule, Collections: []string{"emailOutbox", "notificationRuleConfigs"}, Fields: []string{"status", "scheduledAt", "enabled", "timing", "scheduleSlots"}, Run: func(ctx context.Context) (time.Time, error) {
		return RunDeliveries(ctx, registry, labels)
	}})
}

func nextDelivery(ctx context.Context, db *mongo.Database) (time.Time, error) {
	var item struct {
		ScheduledAt string `bson:"scheduledAt"`
	}
	err := db.Collection("emailOutbox").FindOne(ctx, bson.M{"status": "PENDING", "scheduledAt": bson.M{"$ne": nil}}, options.FindOne().SetProjection(bson.M{"scheduledAt": 1}).SetSort(bson.D{{Key: "scheduledAt", Value: 1}})).Decode(&item)
	if errors.Is(err, mongo.ErrNoDocuments) {
		return time.Time{}, nil
	}
	if err != nil {
		return time.Time{}, err
	}
	return time.Parse(time.RFC3339Nano, item.ScheduledAt)
}

func RunDeliveries(ctx context.Context, registry *jobs.NotificationRuleRegistry, labels *localization.Cache) (time.Time, error) {
	first, err := nextDelivery(ctx, registry.DB)
	if err != nil || first.IsZero() || first.After(time.Now()) {
		return first, err
	}
	groups, err := registry.ConfiguredGroups(ctx, deliveryRule)
	if err != nil {
		return time.Time{}, err
	}
	batch := 25
	if n, err := strconv.Atoi(os.Getenv("EMAIL_PROMOTIONS_DELIVERY_BATCH_SIZE")); err == nil {
		batch = max(1, n)
	}
	delivery := mail.Delivery{DB: registry.DB, Demo: registry.Demo, Labels: labels, Subscriptions: mail.Subscriptions{Secrets: platform.DeploymentSecrets{}}}
	catalog := messageLabels(labels.Bundle("en", "", "").Data)
	for _, job := range groups {
		run, err := job.Begin(ctx, jobs.ScheduledJob, catalog["admin.jobs.run.detail.scheduled.started"], deliveryRule, time.Now())
		if err != nil {
			return time.Time{}, err
		}
		if run == nil {
			continue
		}
		if err := sendPending(ctx, job, delivery, batch, catalog.detail("failed")); err != nil {
			_, finishErr := run.Finish(ctx, 0, "failed", catalog.detail("failed"))
			return time.Time{}, errors.Join(err, finishErr)
		}
		if _, err = run.Finish(ctx, 0, "completed", catalog["admin.jobs.run.detail.scheduled.completed"]); err != nil {
			return time.Time{}, err
		}
	}
	next, err := nextDelivery(ctx, registry.DB)
	if retry := time.Now().Add(time.Minute); !next.IsZero() && next.Before(retry) {
		next = retry
	}
	return next, err
}

func sendPending(ctx context.Context, job jobs.JobRule, delivery mail.Delivery, batch int, failure string) error {
	queue := delivery.DB.Collection("emailOutbox")
	due := bson.M{"baseGroupId": job.Group, "status": "PENDING", "scheduledAt": bson.M{"$lte": util.ISO(time.Now())}}
	order := bson.D{{Key: "scheduledAt", Value: 1}, {Key: "createdDate", Value: 1}}
	cursor, err := queue.Find(ctx, due, options.Find().SetSort(order).SetLimit(int64(batch)).SetProjection(bson.M{"_id": 1}))
	if err != nil {
		return err
	}
	defer cursor.Close(ctx)
	for cursor.Next(ctx) {
		// Claim the current contents and preserve the original BSON id.
		id := cursor.Current.Lookup("_id")
		due["_id"] = id
		var row bson.M
		claim := bson.M{"status": "SENDING", "updatedDate": util.ISO(time.Now()), "updatedUser": deliveryActor}
		err := queue.FindOneAndUpdate(ctx, due, bson.M{"$set": claim}).Decode(&row)
		if errors.Is(err, mongo.ErrNoDocuments) {
			continue
		}
		if err != nil {
			return err
		}
		vars, _ := row["templateVariables"].(bson.M)
		html, _ := row["htmlBody"].(string)
		text, _ := row["textBody"].(string)
		result, err := delivery.SendDefault(ctx, api.EmailSendRequest{
			ToEmail: stageText(row, "recipientEmail"), ToName: stageText(row, "recipientName"), Subject: stageText(row, "subject"), HTMLBody: html, TextBody: text,
			FromEmail: util.FirstNonBlank(os.Getenv("EMAIL_FROM_EMAIL"), "no-reply@myscoutee.local"), FromName: util.FirstNonBlank(stageText(vars, "product_name"), os.Getenv("EMAIL_FROM_NAME"), "MyScoutee"),
			ReplyTo: util.FirstNonBlank(os.Getenv("EMAIL_REPLY_TO"), "support@myscoutee.local"), Category: stageText(row, "category"), Metadata: map[string]string{"ruleKey": stageText(row, "ruleKey"), "templateKey": stageText(row, "templateKey"), "userId": stageText(row, "userId")}})
		now := util.ISO(time.Now())
		fields := bson.M{"provider": mail.CurrentProviderKey(), "updatedDate": now, "updatedUser": deliveryActor, "errorMessage": ""}
		switch {
		case err != nil:
			fields["status"], fields["errorMessage"] = "FAILED", failure
		case result.Suppressed:
			fields["status"] = "UNSUBSCRIBED"
		case result.Accepted:
			fields["status"], fields["sentDate"], fields["providerMessageId"] = "SENT", now, strings.TrimSpace(result.ProviderMessageID)
		default:
			fields["status"], fields["errorMessage"] = "FAILED", strings.TrimSpace(result.ErrorMessage)
		}
		if _, err = queue.UpdateOne(ctx, bson.M{"_id": id, "status": "SENDING"}, bson.M{"$set": fields, "$inc": bson.M{"attemptCount": 1}}); err != nil {
			return err
		}
	}
	return cursor.Err()
}
