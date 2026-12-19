package service

import (
	"context"
	"errors"
	changes "github.com/fssrepository/myscoutee-base/server/go/common/config/mongo"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"strings"
	"time"
)

const RateRule = "payment-exchange-rates"

func WatchExchangeRates(stream *changes.Changes, registry *jobs.NotificationRuleRegistry, outbox jobs.Outbox) {
	stream.Watch(changes.Subscription{Name: RateRule, Collections: []string{"notificationRuleConfigs"}, Fields: []string{"enabled", "timing", "scheduleSlots"}, Run: func(ctx context.Context) (time.Time, error) {
		groups, err := registry.ConfiguredGroups(ctx, RateRule)
		if err != nil {
			return time.Time{}, err
		}
		var failure error
		for _, job := range groups {
			run, err := job.Begin(ctx, jobs.ScheduledJob, "admin.jobs.exchange.refreshing", "exchange-rate-job", time.Now())
			if err == nil {
				if run == nil {
					err = fillMissingEuro(ctx, outbox, job.Group, false)
				} else {
					err = RefreshExchangeRates(ctx, outbox, job.Group, run)
				}
			}
			failure = errors.Join(failure, err)
		}
		return time.Now().Add(time.Minute), failure
	}})
}

func RefreshExchangeRates(ctx context.Context, outbox jobs.Outbox, group *string, run *jobs.JobRun) error {
	count, status, err := importExchangeRates(ctx, outbox, group)
	detail := "admin.jobs.exchange.completed"
	if err != nil {
		status = "failed"
		detail = "admin.jobs.exchange.failed"
	} else if status == "skipped" {
		detail = "admin.jobs.exchange.unconfigured"
	}
	_, finishErr := run.Finish(ctx, count, status, detail)
	return errors.Join(err, finishErr)
}

func importExchangeRates(ctx context.Context, outbox jobs.Outbox, group *string) (int, string, error) {
	db := outbox.DB
	var config bson.M
	err := db.Collection("deploymentConfigurations").FindOne(ctx, bson.M{"_id": "deployment-configuration"}, options.FindOne().SetProjection(bson.M{"payment.exchangeRateUrl": 1})).Decode(&config)
	if err != nil {
		return 0, "", err
	}
	payment, _ := config["payment"].(bson.M)
	raw := strings.TrimSpace(text(payment, "exchangeRateUrl"))
	if raw == "" {
		return 0, "skipped", nil
	}
	rows, err := fetchExchangeRates(ctx, raw, outbox.Demo)
	if err != nil {
		return 0, "", err
	}
	if err = saveObservations(ctx, db, group, rows); err != nil {
		return 0, "", err
	}
	if err = fillMissingEuro(ctx, outbox, group, true); err != nil {
		return 0, "", err
	}
	return len(rows), "completed", nil
}
