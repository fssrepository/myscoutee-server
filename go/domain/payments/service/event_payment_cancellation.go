package service

import (
	"cmp"
	"context"
	"errors"
	"fmt"
	changes "github.com/fssrepository/myscoutee-base/server/go/common/config/mongo"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	events "github.com/fssrepository/myscoutee-server/go/domain/events/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"time"
)

const cancellationRule = "event-cancellation"

func cancellationScope(id string) bson.M {
	return bson.M{"$or": bson.A{bson.M{"sourceId": id}, bson.M{"contextEventId": id}, bson.M{"slotSourceId": id}},
		"auditKind": "payment", "amount": bson.M{"$gt": 0}, "status": bson.M{"$in": []string{"authorized", "approved", "captured", "partially_refunded", "refunded"}}}
}
func remainingRefund() bson.M {
	return bson.M{"$lt": bson.A{bson.M{"$ifNull": bson.A{"$refundedAmount", 0}}, "$amount"}}
}
func cancellationUsers(ctx context.Context, db *mongo.Database, id string, eligible bool) ([]string, error) {
	filter := cancellationScope(id)
	if eligible {
		filter["eventChangeRefundEligible"] = true
	}
	var users []string
	err := db.Collection("payments").Distinct(ctx, "userId", filter).Decode(&users)
	return users, err
}

func grantChangedTerms(ctx context.Context, outbox jobs.Outbox, event bson.M) error {
	id, stamp := text(event, "sourceId"), text(event, "paidTermsChangedAtIso")
	if id == "" || stamp == "" {
		return errors.New("missing terms revision")
	}
	paidAt := bson.M{"$ifNull": bson.A{"$capturedAtIso", bson.M{"$ifNull": bson.A{"$gatewayApprovedAtIso", "$createdDate"}}}}
	scope := cancellationScope(id)
	scope["$expr"] = bson.M{"$and": bson.A{bson.M{"$lte": bson.A{paidAt, stamp}}, remainingRefund()}}
	scope["bookingStatus"] = bson.M{"$ne": "cancelled"}
	scope["eventChangeRefundEligible"] = bson.M{"$ne": true}
	_, err := outbox.DB.Collection("payments").UpdateMany(ctx, scope, bson.M{"$set": bson.M{"eventChangeRefundEligible": true}, "$inc": bson.M{"version": int64(1)}})
	if err != nil {
		return err
	}
	users, err := cancellationUsers(ctx, outbox.DB, id, true)
	if err != nil {
		return err
	}
	return events.FinishChangedTerms(ctx, outbox, event, users)
}

// A shared database has one scheduler for both modes. Keep the recorded mode
// for payment processing and notifications without switching databases.
func cancellationOutbox(box jobs.Outbox, row bson.M, shared bool) jobs.Outbox {
	if shared && text(row, "cancellationSessionMode") == "DEMO" {
		box.Demo = true
	}
	return box
}

func cancellationModeMatches(row bson.M, demo bool) bool {
	switch text(row, "cancellationSessionMode") {
	case "":
		return true
	case "DEMO":
		return demo
	case "REAL":
		return !demo
	}
	return false
}

func refundCancelledEvent(ctx context.Context, outbox jobs.Outbox, event bson.M) error {
	id := text(event, "sourceId")
	if id == "" || !cancellationModeMatches(event, outbox.Demo) {
		return errors.New("invalid event cancellation scope")
	}
	pending := cancellationScope(id)
	pending["$and"] = bson.A{bson.M{"$or": bson.A{bson.M{"bookingStatus": bson.M{"$ne": "cancelled"}}, bson.M{"$expr": remainingRefund()}}}}
	payments := outbox.DB.Collection("payments")
	batch, err := store.Find[bson.M](ctx, payments, pending, options.Find().SetLimit(20))
	if err != nil {
		return err
	}
	var failure error
	for _, payment := range batch {
		if _, status := completeEventCancellation(ctx, outbox.DB, outbox.Demo, payment, "event-cancelled"); status != 200 {
			failure = fmt.Errorf("event cancellation refund pending (%d)", status)
		}
	}
	paid, err := cancellationUsers(ctx, outbox.DB, id, false)
	if err != nil {
		return err
	}
	err = payments.FindOne(ctx, pending, options.FindOne().SetProjection(bson.M{"_id": 1})).Err()
	complete := errors.Is(err, mongo.ErrNoDocuments)
	if err != nil && !complete {
		return err
	}
	return errors.Join(failure, events.FinishCancellation(ctx, outbox, event, paid, complete && failure == nil))
}

type ApplyRemoval func(context.Context, jobs.Outbox, bson.M, string, string) int

func WatchCancellations(stream *changes.Changes, registry *jobs.NotificationRuleRegistry, outbox jobs.Outbox, shared bool, remove ApplyRemoval) {
	stream.Watch(changes.Subscription{Name: "event-cancellations", Collections: []string{"events", "payments"}, Fields: []string{"cancelledAtIso", "cancellationRefundsComplete", "paidTermsRefundsPending", "auditKind", "refundRequestedTargetAmount"}, Run: func(ctx context.Context) (time.Time, error) {
		return RunCancellations(ctx, registry, outbox, shared, remove)
	}})
}

func hasCancellationWork(ctx context.Context, db *mongo.Database) (bool, error) {
	filter := bson.M{"$or": bson.A{bson.M{"cancelledAtIso": bson.M{"$ne": nil}, "cancellationRefundsComplete": false}, bson.M{"paidTermsRefundsPending": true}}}
	err := db.Collection("events").FindOne(ctx, filter, options.FindOne().SetProjection(bson.M{"_id": 1})).Err()
	if errors.Is(err, mongo.ErrNoDocuments) {
		err = db.Collection("payments").FindOne(ctx, requestedCancellations(), options.FindOne().SetProjection(bson.M{"_id": 1})).Err()
	}
	if errors.Is(err, mongo.ErrNoDocuments) {
		return false, nil
	}
	return err == nil, err
}

func RunCancellations(ctx context.Context, registry *jobs.NotificationRuleRegistry, outbox jobs.Outbox, shared bool, remove ApplyRemoval) (time.Time, error) {
	if pending, err := hasCancellationWork(ctx, outbox.DB); err != nil || !pending {
		return time.Time{}, err
	}
	groups, err := registry.ConfiguredGroups(ctx, cancellationRule)
	if err != nil {
		return time.Time{}, err
	}
	var failure error
	for _, job := range groups {
		outbox.Group = ""
		if job.Group != nil {
			outbox.Group = *job.Group
		}
		failure = errors.Join(failure, cancellationGroup(ctx, job, outbox, shared, remove))
	}
	pending, err := hasCancellationWork(ctx, outbox.DB)
	if err != nil || !pending {
		return time.Time{}, errors.Join(failure, err)
	}
	return time.Now().Add(5 * time.Second), failure
}

func cancellationGroup(ctx context.Context, job jobs.JobRule, outbox jobs.Outbox, shared bool, remove ApplyRemoval) error {
	cancelled, changed, err := events.CancellationEvents(ctx, outbox.DB, job.Group, outbox.Routing)
	if err != nil {
		return err
	}
	requested, err := store.OwnerScoped(ctx, outbox.DB.Collection("payments"), requestedCancellations(), nil, 0, 20, func(row bson.M) string { return text(row, "userId") }, func(ctx context.Context, ids []string) (map[string]bool, error) {
		return accounts.MatchingOwners(ctx, outbox.DB, outbox.Routing, job.Group, ids)
	})
	if err != nil || len(cancelled)+len(changed)+len(requested) == 0 {
		return err
	}
	run, err := job.Begin(ctx, jobs.ScheduledJob, "Scheduled processing started.", cancellationRule, time.Now())
	if err != nil || run == nil {
		return err
	}
	var failure error
	// Prefer cancellation over changed terms. Multiple owner copies share the same source.
	seen := map[string]bool{}
	for i, list := range [][]bson.M{cancelled, changed} {
		for _, event := range list {
			id := text(event, "sourceId")
			if seen[id] {
				continue
			}
			seen[id] = true
			if i == 0 {
				err = refundCancelledEvent(ctx, cancellationOutbox(outbox, event, shared), event)
			} else {
				err = grantChangedTerms(ctx, outbox, event)
			}
			failure = errors.Join(failure, err)
		}
	}
	for _, row := range requested {
		failure = errors.Join(failure, finishRequestedCancellation(ctx, cancellationOutbox(outbox, row, shared), row, remove))
	}
	_, err = run.Finish(ctx, 0, "completed", "Scheduled processing completed.")
	return errors.Join(failure, err)
}

// Persist the full target before removing a member. A prior refund request retains its owner and reason.
func QueueAdminRemovals(ctx context.Context, db *mongo.Database, demo bool, id string, users []string, actor string) error {
	if id == "" || len(users) == 0 {
		return nil
	}
	mode := "REAL"
	if demo {
		mode = "DEMO"
	}
	filter := cancellationScope(id)
	filter["userId"] = bson.M{"$in": users}
	filter["bookingStatus"] = bson.M{"$ne": "cancelled"}
	filter["refundRequestedTargetAmount"] = nil
	_, err := db.Collection("payments").UpdateMany(ctx, filter, mongo.Pipeline{
		bson.D{{Key: "$set", Value: bson.M{
			"refundRequestedTargetAmount": "$amount", "cancellationRequestedBy": bson.M{"$literal": actor}, "cancellationReason": "event-member-removed", "cancellationSessionMode": mode,
			"version": bson.M{"$add": bson.A{bson.M{"$ifNull": bson.A{"$version", 0}}, int64(1)}},
		}}},
	})
	return err
}

func requestedCancellations() bson.D {
	return bson.D{{Key: "auditKind", Value: "payment"}, {Key: "refundRequestedTargetAmount", Value: bson.M{"$gt": 0}}}
}

func finishRequestedCancellation(ctx context.Context, outbox jobs.Outbox, payment bson.M, remove ApplyRemoval) error {
	id, uid := text(payment, "sourceId"), text(payment, "userId")
	if text(payment, "fulfillmentKind") == "client" {
		id = cmp.Or(text(payment, "contextEventId"), id)
	}
	reason := cmp.Or(text(payment, "cancellationReason"), "event-terms-changed")
	actor := uid
	if reason == "event-member-removed" {
		actor = text(payment, "cancellationRequestedBy")
	}
	if uid == "" || id == "" || actor == "" || !cancellationModeMatches(payment, outbox.Demo) {
		return errors.New("invalid booking cancellation scope")
	}
	db := outbox.DB
	if _, code := completeEventCancellation(ctx, db, outbox.Demo, payment, reason); code != 200 {
		return fmt.Errorf("booking refund pending (%d)", code)
	}
	// The synchronous action normally removed this member before the worker was scheduled.
	current, err := store.One[bson.M](db.Collection("activityMembers").FindOne(ctx, bson.M{"ownerType": "event", "ownerId": id, "userId": uid}, options.FindOne().SetProjection(bson.M{"status": 1})))
	if err != nil {
		return err
	}
	if current != nil && text(*current, "status") != "deleted" {
		var profile bson.M
		if err := db.Collection("users").FindOne(ctx, bson.M{"userId": actor}).Decode(&profile); err != nil {
			return err
		}
		if code := remove(ctx, outbox, profile, id, uid); code != 200 {
			return fmt.Errorf("membership cancellation pending (%d)", code)
		}
	}
	users, err := cancellationUsers(ctx, db, id, true)
	if err != nil {
		return err
	}
	if err = events.RefreshRefundEligibility(ctx, db, id, users); err != nil {
		return err
	}
	if err = events.NotifyCancellation(ctx, outbox, id, "", []string{uid}, "event-booking-cancelled", "payment-"+paymentID(payment), uid); err != nil {
		return err
	}
	_, err = db.Collection("payments").UpdateOne(ctx, bson.M{"_id": payment["_id"], "bookingStatus": "cancelled", "refundRequestedTargetAmount": payment["refundRequestedTargetAmount"]}, bson.M{"$unset": bson.M{"refundRequestedTargetAmount": ""}, "$inc": bson.M{"version": int64(1)}})
	return err
}

func RequestParticipantCancellation(ctx context.Context, outbox jobs.Outbox, id, uid string) int {
	scope := cancellationScope(id)
	scope["userId"], scope["eventChangeRefundEligible"] = uid, true
	rows, err := store.Find[bson.M](ctx, outbox.DB.Collection("payments"), scope, options.Find().SetProjection(bson.M{"_id": 1}))
	if err != nil {
		return 503
	}
	if len(rows) == 0 {
		return 409
	}
	for _, row := range rows {
		if _, code := RequestRefund(ctx, outbox.DB, outbox, uid, paymentID(row), true); code != 200 {
			return code
		}
	}
	return 200
}
