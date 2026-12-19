package service

import (
	"cmp"
	"context"
	"errors"
	"time"

	changes "github.com/fssrepository/myscoutee-base/server/go/common/config/mongo"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	notify "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/api"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

const watchRule = "event-watchlist"

type refreshWatchers func(context.Context, *mongo.Database, []string) error

func WatchAvailability(stream *changes.Changes, registry *jobs.NotificationRuleRegistry, outbox jobs.Outbox, refresh refreshWatchers) {
	stream.Watch(changes.Subscription{Name: watchRule, Collections: []string{subscriptions, "notificationRuleConfigs"}, Fields: []string{"eventId", "enabled", "timing", "scheduleSlots"}, Run: func(ctx context.Context) (time.Time, error) {
		return RunAvailability(ctx, registry, outbox, refresh)
	}})
}

func RunAvailability(ctx context.Context, registry *jobs.NotificationRuleRegistry, outbox jobs.Outbox, refresh refreshWatchers) (time.Time, error) {
	err := registry.DB.Collection(subscriptions).FindOne(ctx, bson.M{}, options.FindOne().SetProjection(bson.M{"_id": 1})).Err()
	if errors.Is(err, mongo.ErrNoDocuments) {
		return time.Time{}, nil
	}
	if err != nil {
		return time.Time{}, err
	}
	failure := runScheduledGroups(ctx, registry, outbox, watchRule, "Unable to check event availability.", func(group *string, scoped jobs.Outbox) error {
		return checkAvailability(ctx, registry.DB, group, scoped, refresh)
	})
	return time.Now().Add(time.Minute), failure
}

func checkAvailability(ctx context.Context, db *mongo.Database, group *string, outbox jobs.Outbox, refresh refreshWatchers) error {
	pipeline, err := eventOwned(ctx, db, group, outbox.Routing, "eventId")
	if err != nil {
		return err
	}
	c := db.Collection(subscriptions)
	cursor, err := c.Aggregate(ctx, pipeline)
	if err != nil {
		return err
	}
	defer cursor.Close(ctx)
	var rows []bson.M
	if err := cursor.All(ctx, &rows); err != nil {
		return err
	}
	ids := make([]string, 0, len(rows))
	for _, row := range rows {
		ids = append(ids, memberText(row, "eventId"))
	}
	events, err := watchEvents(ctx, db, util.DistinctIDs(ids))
	if err != nil {
		return err
	}
	now := util.ISO(time.Now())
	var redundant bson.A
	var users []string
	for _, row := range rows {
		event := events[memberText(row, "eventId")]
		if event == nil {
			continue
		}
		uid := memberText(row, "userId")
		key := store.MongoID(memberID(row))
		if watchMember(event, uid) {
			redundant = append(redundant, key)
			users = append(users, uid)
			continue
		}
		full, capacity := watchAvailability(event)
		previous := row["lastObservedAvailableCapacity"]
		increased := capacity > accounts.Count(previous)
		if previous == nil {
			increased = row["lastObservedFull"] == true && !full
		}
		if increased {
			visible, err := watchVisible(ctx, db, event, uid)
			if err != nil {
				return err
			}
			if visible {
				if err := notifyAvailability(ctx, outbox, event, uid); err != nil {
					return err
				}
			}
		}
		if previous != nil && accounts.Count(previous) == capacity && row["lastObservedFull"] == full {
			continue
		}
		update := bson.M{"lastObservedFull": full, "lastObservedAvailableCapacity": capacity, "updatedDate": now, "updatedUser": watchRule}
		if _, err = c.UpdateOne(ctx, bson.M{"_id": key}, bson.M{"$set": update}); err != nil {
			return err
		}
	}
	if len(redundant) == 0 {
		return nil
	}
	if _, err = c.DeleteMany(ctx, bson.M{"_id": bson.M{"$in": redundant}}); err != nil {
		return err
	}
	return refresh(ctx, db, util.DistinctIDs(users))
}

func notifyAvailability(ctx context.Context, outbox notify.NotificationDelivery, event bson.M, uid string) error {
	id := memberText(event, "sourceId")
	title := cmp.Or(memberText(event, "title"), "Event available")
	const kind = "event-watchlist-available"
	_, err := outbox.Enqueue(ctx, notify.NotificationIntent{
		Type: kind, EntityType: "event", EntityID: id, RecipientScope: "event-watchers", RecipientUserIDs: []string{uid}, Title: title,
		Body: "A new spot is available. Open the event to book it.", ClickURL: "/game", IconURL: memberText(event, "imageUrl"),
		Tag: kind + "-" + id + "-" + uid, CreatedUser: watchRule, Payload: map[string]string{
			"eventId": id, "eventTitle": title, "eventScope": "watchlist",
			"notification_title_key":   "notification.event.watchlist.available.title",
			"notification_message_key": "notification.event.watchlist.available.message",
			"notification_tone":        "success", "notification_avatar_icon": "visibility",
		},
	})
	return err
}
