package service

import (
	"context"
	"errors"
	"fmt"
	"time"

	changes "github.com/fssrepository/myscoutee-base/server/go/common/config/mongo"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	affinity "github.com/fssrepository/myscoutee-server/go/domain/affinity/service"
	"github.com/fssrepository/myscoutee-server/go/domain/events/dto"
	events "github.com/fssrepository/myscoutee-server/go/domain/events/service"
	repo "github.com/fssrepository/myscoutee-server/go/domain/payments/repository"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

type ExpireMembership func(context.Context, *mongo.Database, *string, string, string, string) error
type refreshCounters func(context.Context, *mongo.Database, []string) error

func WatchBasketExpiry(stream *changes.Changes, registry *jobs.NotificationRuleRegistry, routing jobs.Routing, expire ExpireMembership) {
	stream.Watch(changes.Subscription{Name: basketPurge, Collections: []string{repo.BasketItems, "notificationRuleConfigs"}, Fields: []string{"expiresAtIso", "status", "resultState", "enabled", "timing", "scheduleSlots"}, Run: func(ctx context.Context) (time.Time, error) {
		return RunBasketExpiry(ctx, registry, routing, expire)
	}})
}

func expiringBasketItems() bson.M {
	filter := repo.BasketFilter(nil, repo.ReservationStates)
	delete(filter, "sourceId")
	filter["status"] = bson.M{"$in": bson.A{"draft", "confirmed", "waiting", "approval-pending", "approved"}}
	filter["expiresAtIso"] = bson.M{"$exists": true, "$nin": bson.A{"", nil}}
	return filter
}

func RunBasketExpiry(ctx context.Context, registry *jobs.NotificationRuleRegistry, routing jobs.Routing, expire ExpireMembership) (time.Time, error) {
	err := registry.DB.Collection(repo.BasketItems).FindOne(ctx, expiringBasketItems(), options.FindOne().SetProjection(bson.M{"_id": 1})).Err()
	if errors.Is(err, mongo.ErrNoDocuments) {
		return time.Time{}, nil
	}
	if err != nil {
		return time.Time{}, err
	}
	rules, err := registry.ConfiguredGroups(ctx, basketPurge)
	if err != nil {
		return time.Time{}, err
	}
	var failure error
	for _, job := range rules {
		now := time.Now()
		run, err := job.Begin(ctx, jobs.ScheduledJob, "Scanning expired checkout basket drafts.", "checkout-basket-purge", now)
		if err != nil {
			failure = errors.Join(failure, err)
			continue
		}
		if run == nil {
			continue
		}
		count, err := purgeBasketItems(ctx, registry.DB, routing, job.Group, util.ISO(now), expire)
		if err != nil {
			_, finishErr := run.Finish(ctx, 0, "failed", "Unable to expire checkout reservations.")
			failure = errors.Join(failure, err, finishErr)
			continue
		}
		detail := "No expired checkout basket items were due."
		if count > 0 {
			detail = fmt.Sprintf("Marked %d expired checkout basket item(s) as deleted.", count)
		}
		if _, err = run.Finish(ctx, count, "completed", detail); err != nil {
			failure = errors.Join(failure, err)
		}
	}
	return time.Now().Add(time.Minute), failure
}

func purgeBasketItems(ctx context.Context, db *mongo.Database, routing jobs.Routing, group *string, now string, expire ExpireMembership) (int, error) {
	filter := expiringBasketItems()
	filter["expiresAtIso"].(bson.M)["$lte"] = now
	rows, err := store.Find[bson.M](ctx, db.Collection(repo.BasketItems), filter, options.Find().SetProjection(bson.M{"userId": 1, "sourceId": 1}))
	if err != nil || len(rows) == 0 {
		return 0, err
	}
	users := make([]string, 0, len(rows))
	for _, row := range rows {
		users = append(users, text(row, "userId"))
	}
	owners, err := accounts.MatchingOwners(ctx, db, routing, group, util.DistinctIDs(users))
	if err != nil {
		return 0, err
	}
	seen := map[[2]string]bool{}
	ids := bson.A{}
	for _, row := range rows {
		uid, id := text(row, "userId"), text(row, "sourceId")
		if !owners[uid] {
			continue
		}
		key := row["_id"]
		if s, ok := key.(string); ok {
			key = store.MongoID(s)
		}
		ids = append(ids, key)
		pair := [2]string{uid, id}
		if seen[pair] {
			continue
		}
		seen[pair] = true
		if err := expire(ctx, db, group, id, uid, now); err != nil {
			return 0, err
		}
	}
	if len(ids) == 0 {
		return 0, nil
	}
	filter["_id"] = bson.M{"$in": ids}
	fields := bson.M{"resultState": "deleted", "pendingCounterTracked": false, "reservationActive": false, "updatedAtIso": now}
	return changeTracked(ctx, db, group, filter, fields, false)
}

func MembershipExpiry(refresh refreshCounters, load func(context.Context, *mongo.Database, string, string) (*dto.CheckoutBasket, error)) ExpireMembership {
	return func(ctx context.Context, db *mongo.Database, group *string, id, uid, now string) error {
		changed, err := events.ExpirePendingCheckout(ctx, db, id, uid, now, func() (bool, error) {
			basket, err := load(ctx, db, uid, id)
			if basket == nil || err != nil {
				return false, err
			}
			for _, item := range basket.Items {
				if item.Status == "pay" || item.ExpiresAtISO > now {
					return true, nil
				}
			}
			return false, nil
		})
		if err != nil {
			return err
		}
		if changed {
			if err = refresh(ctx, db, []string{uid}); err != nil {
				return err
			}
			if err = affinity.EventMembersChanged(ctx, db, id, uid); err != nil {
				return err
			}
		}
		return nil
	}
}
