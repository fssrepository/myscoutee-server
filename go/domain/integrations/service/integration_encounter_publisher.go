package service

import (
	"context"
	"errors"
	changes "github.com/fssrepository/myscoutee-base/server/go/common/config/mongo"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	events "github.com/fssrepository/myscoutee-server/go/domain/events/service"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"log"
	"time"
)

func WatchEncounters(stream *changes.Changes, registry *jobs.NotificationRuleRegistry, routing jobs.Routing) {
	stream.Watch(changes.Subscription{Name: "mingle-publication", Collections: []string{"activityMingleSessions"}, Fields: []string{"status", "encountersPublished"}, Run: func(ctx context.Context) (time.Time, error) {
		return PublishPendingEncounters(ctx, registry, routing)
	}})
}

func PublishPendingEncounters(ctx context.Context, registry *jobs.NotificationRuleRegistry, routing jobs.Routing) (time.Time, error) {
	db := registry.DB
	if pending, err := events.HasPendingPublication(ctx, db); err != nil || !pending {
		return time.Time{}, err
	}
	groups, err := registry.ConfiguredGroups(ctx, "integration-encounters")
	if err != nil {
		return time.Time{}, err
	}
	var failure error
	for _, job := range groups {
		rows, err := events.PendingPublication(ctx, db, job.Group, routing)
		if err == nil && len(rows) > 0 {
			err = events.RunScheduledGroup(ctx, job, "Unable to publish encounters.", func() error {
				if err := events.PublicationOwners(ctx, db, rows); err != nil {
					return err
				}
				for _, row := range rows {
					if err := publishEncounters(ctx, db, row); err != nil {
						log.Printf("Mingle publication pending for %q", row.EventID)
					}
				}
				return nil
			})
		}
		failure = errors.Join(failure, err)
	}
	pending, err := events.HasPendingPublication(ctx, db)
	if pending {
		return time.Now().Add(5 * time.Second), failure
	}
	return time.Time{}, errors.Join(failure, err)
}

func publishEncounters(ctx context.Context, db *mongo.Database, row events.MinglePublication) error {
	if row.Owner != "" {
		if err := enqueueEncounters(ctx, db, row.Owner, row.EventID); err != nil {
			return err
		}
	}
	return row.Acknowledge(ctx, db)
}
