package service

import (
	"context"
	"errors"
	"fmt"
	changes "github.com/fssrepository/myscoutee-base/server/go/common/config/mongo"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	notify "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/api"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"time"
)

const expiryRule = "payment-method-expiry"
const expiryActor = "payment-method-expiry-task"

func WatchCardExpiry(stream *changes.Changes, registry *jobs.NotificationRuleRegistry, outbox jobs.Outbox) {
	stream.Watch(changes.Subscription{Name: expiryRule, Collections: []string{cards, "notificationRuleConfigs"}, Fields: []string{"expiryKey", "status", "expiredNotifiedAtIso", "enabled", "timing", "scheduleSlots"}, Run: func(ctx context.Context) (time.Time, error) { return RunCardExpiry(ctx, registry, outbox) }})
}

func RunCardExpiry(ctx context.Context, registry *jobs.NotificationRuleRegistry, outbox jobs.Outbox) (time.Time, error) {
	groups, err := registry.ConfiguredGroups(ctx, expiryRule)
	if err != nil {
		return time.Time{}, err
	}
	var failure error
	for _, job := range groups {
		now := time.Now().UTC()
		run, err := job.Begin(ctx, jobs.ScheduledJob, "Scanning expired saved payment cards.", expiryActor, now)
		if err != nil {
			failure = errors.Join(failure, err)
			continue
		}
		if run == nil {
			continue
		}
		outbox.Group = ""
		if job.Group != nil {
			outbox.Group = *job.Group
		}
		count, err := expireCards(ctx, outbox, job.Group, now.Year()*100+int(now.Month()))
		if err != nil {
			_, finishErr := run.Finish(ctx, 0, "failed", "Unable to expire saved payment cards.")
			failure = errors.Join(failure, err, finishErr)
			continue
		}
		detail := "No expired saved payment cards were due."
		if count > 0 {
			detail = fmt.Sprintf("Expired and queued notifications for %d saved payment card(s).", count)
		}
		if _, err = run.Finish(ctx, count, "completed", detail); err != nil {
			failure = errors.Join(failure, err)
		}
	}
	return time.Now().Add(time.Minute), failure
}

func expireCards(ctx context.Context, outbox jobs.Outbox, group *string, currentMonth int) (int, error) {
	collection := outbox.DB.Collection(cards)
	filter := bson.D{{Key: "status", Value: "active"}, {Key: "expiryKey", Value: bson.M{"$lt": currentMonth}}, {Key: "expiredNotifiedAtIso", Value: nil}}
	count := 0
	for {
		rows, err := store.OwnerScoped(ctx, collection, filter, bson.D{{Key: "expiryKey", Value: 1}}, 0, 100, func(row bson.M) string { return text(row, "userId") }, func(ctx context.Context, ids []string) (map[string]bool, error) {
			return accounts.MatchingOwners(ctx, outbox.DB, outbox.Routing, group, ids)
		})
		if err != nil {
			return count, err
		}
		before := count
		for _, row := range rows {
			uid, id, last4 := text(row, "userId"), paymentID(row), text(row, "last4")
			if uid == "" {
				continue
			}
			now := util.ISO(time.Now())
			payload := map[string]string{"paymentMethodId": id, "provider": text(row, "provider"), "last4": last4, "notification_title_key": "notification.payment.card.expired.title", "notification_message_key": "notification.payment.card.expired.message", "notification_tone": "warning", "notification_avatar_icon": "credit_card_off"}
			_, err = outbox.Enqueue(ctx, notify.NotificationIntent{Type: "payment-card-expired", EntityType: "payment-method", EntityID: id, RecipientScope: "payment-method-owner", RecipientUserIDs: []string{uid}, Title: "Payment card expired", Body: "Your saved card ending in " + last4 + " has expired.", ClickURL: "/home", IconURL: "/assets/logo/heart.webp", BadgeURL: "/assets/logo/heart.webp", Tag: "payment-card-expired-" + id, Payload: payload, CreatedUser: expiryActor})
			if err != nil {
				return count, err
			}
			result, err := collection.UpdateOne(ctx, bson.M{"_id": store.MongoID(id), "userId": uid, "status": "active", "expiredNotifiedAtIso": nil}, bson.M{"$set": bson.M{"status": "expired", "expiredNotifiedAtIso": now, "updatedAtIso": now}, "$inc": bson.M{"version": int64(1)}})
			if err != nil {
				return count, err
			}
			count += int(result.ModifiedCount)
		}
		if len(rows) < 100 || count == before {
			return count, nil
		}
	}
}
