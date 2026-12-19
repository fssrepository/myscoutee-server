package service

import (
	"context"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	notify "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/api"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	access "github.com/fssrepository/myscoutee-server/go/domain/access/security"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"slices"
	"strings"
	"time"
)

func CancellationEvents(ctx context.Context, db *mongo.Database, group *string, routing jobs.Routing) ([]bson.M, []bson.M, error) {
	scope, err := eventWorkspaceCriteria(ctx, db, group, routing)
	if err != nil {
		return nil, nil, err
	}
	load := func(filter bson.M) ([]bson.M, error) {
		filter["workspaceGroupId"] = scope
		return store.Find[bson.M](ctx, db.Collection("events"), filter, options.Find().SetLimit(10).SetProjection(bson.M{"sourceId": 1, "title": 1, "cancelledAtIso": 1, "cancelledByUserId": 1, "cancellationSessionMode": 1, "paidTermsChangedAtIso": 1, "paidTermsChangedBy": 1, "acceptedMemberUserIds": 1, "pendingMemberUserIds": 1, "invitedMemberUserIds": 1, "pendingRequestMemberUserIds": 1}))
	}
	cancelled, err := load(bson.M{"cancelledAtIso": bson.M{"$ne": nil}, "cancellationRefundsComplete": false})
	if err != nil {
		return nil, nil, err
	}
	changed, err := load(bson.M{"paidTermsRefundsPending": true})
	return cancelled, changed, err
}

func NotifyCancellation(ctx context.Context, outbox notify.NotificationDelivery, id, title string, users []string, kind, revision, actor string) error {
	users = util.DistinctIDs(users)
	if kind != "event-booking-cancelled" {
		users = slices.DeleteFunc(users, func(id string) bool { return id == actor })
	}
	if len(users) == 0 {
		return nil
	}
	op := kind + ":" + id + ":" + revision
	payload := map[string]string{"sourceId": id, "eventId": id, "notification_title_key": "notification.kind." + kind + ".title", "notification_message_key": "notification.kind." + kind + ".message"}
	_, err := outbox.EnqueueOnce(ctx, op, notify.NotificationIntent{Type: kind, EntityType: "event", EntityID: id, RecipientScope: "event-participant", RecipientUserIDs: users, Title: title, Body: "Event booking updated.", ClickURL: "/game", IconURL: "/assets/logo/heart.webp", BadgeURL: "/assets/logo/heart.webp", Tag: op, Payload: payload, CreatedUser: actor})
	return err
}

func RefreshRefundEligibility(ctx context.Context, db *mongo.Database, id string, users []string) error {
	if users == nil {
		users = []string{}
	}
	_, err := db.Collection("events").UpdateMany(ctx, bson.M{"sourceId": id}, bson.M{"$set": bson.M{"refundEligibleUserIds": users}})
	return err
}

func FinishCancellation(ctx context.Context, outbox jobs.Outbox, event bson.M, paid []string, complete bool) error {
	id, revision := field(event, "sourceId"), field(event, "cancelledAtIso")
	audience := []string{}
	for _, key := range []string{"acceptedMemberUserIds", "pendingMemberUserIds", "invitedMemberUserIds", "pendingRequestMemberUserIds"} {
		audience = append(audience, accounts.ProfileStrings(event[key])...)
	}
	title, ok := event["title"].(string)
	if !ok {
		title = "Event"
	}
	if err := NotifyCancellation(ctx, outbox, id, title, append(audience, paid...), "event-cancelled", revision, field(event, "cancelledByUserId")); err != nil || !complete {
		return err
	}
	if err := reconcileParticipation(ctx, outbox.DB, id, nil); err != nil {
		return err
	}
	_, err := outbox.DB.Collection("events").UpdateMany(ctx, bson.M{"sourceId": id, "cancelledAtIso": revision}, bson.M{"$set": bson.M{"cancellationRefundsComplete": true, "refundEligibleUserIds": []string{}}})
	return err
}

func FinishChangedTerms(ctx context.Context, outbox jobs.Outbox, event bson.M, eligible []string) error {
	id, stamp := field(event, "sourceId"), field(event, "paidTermsChangedAtIso")
	if err := RefreshRefundEligibility(ctx, outbox.DB, id, eligible); err != nil {
		return err
	}
	title, ok := event["title"].(string)
	if !ok {
		title = "Event"
	}
	if err := NotifyCancellation(ctx, outbox, id, title, eligible, "event-paid-terms-changed", stamp, field(event, "paidTermsChangedBy")); err != nil {
		return err
	}
	_, err := outbox.DB.Collection("events").UpdateMany(ctx, bson.M{"sourceId": id, "paidTermsChangedAtIso": stamp}, bson.M{"$set": bson.M{"paidTermsRefundsProjectedAtIso": stamp, "paidTermsRefundsPending": false}})
	return err
}

type EventAction struct {
	Event, Before bson.M
	ID, Actor     string
	Admin         bool
}

func PrepareEventAction(ctx context.Context, db *mongo.Database, user bson.M, id string) (*EventAction, error) {
	uid := memberText(user, "userId")
	if id == "" || uid == "" {
		return nil, nil
	}
	event, err := JoinEventRecord(ctx, db, id, false)
	if err != nil || event == nil || event["workspaceGroupId"] != user["workspaceGroupId"] {
		return nil, err
	}
	before, err := JoinSnapshot(ctx, db, id)
	if err != nil {
		return nil, err
	}
	return &EventAction{Event: event, Before: before, ID: id, Actor: uid, Admin: event["creatorUserId"] == uid || joinHas(before, "admins", uid)}, nil
}

func (a *EventAction) LifecycleResult(ctx context.Context, db *mongo.Database, action, reason string, changed bool) (bson.M, error) {
	event, err := JoinEventRecord(ctx, db, a.ID, false)
	if err != nil {
		return nil, err
	}
	snapshot, err := JoinSnapshot(ctx, db, a.ID)
	if err != nil {
		return nil, err
	}
	result := JoinResult(event, snapshot, a.ID, "", strings.ToLower(StoredStatus(event)), "", "", changed)
	result["action"] = action
	if reason != "" {
		result["reason"] = reason
	}
	return result, nil
}

// Only the first cancellation opens the refund queue. Replayed actions retain its timestamp and completion flag.
func (a *EventAction) CancelAsOrganizer(ctx context.Context, db *mongo.Database, user bson.M, demo bool, enqueue func(context.Context, *mongo.Database, string, string) error, suspend func(context.Context, *mongo.Database, string, string, string) error) (bson.M, error) {
	if !a.Admin {
		return nil, nil
	}
	allowed, err := access.EventMemberAllowed(ctx, db, "event.delete", a.ID, user)
	if err != nil || !allowed {
		return nil, err
	}
	mode := "REAL"
	if demo {
		mode = "DEMO"
	}
	now := util.ISO(time.Now())
	filter := bson.M{"sourceId": a.ID, "workspaceGroupId": a.Event["workspaceGroupId"]}
	first := bson.M{"$eq": bson.A{bson.M{"$ifNull": bson.A{"$cancelledAtIso", ""}}, ""}}
	initial := func(k string, v any) bson.M { return bson.M{"$cond": bson.A{first, bson.M{"$literal": v}, "$" + k}} }
	fields := bson.M{"cancellationSessionMode": mode, "cancelledAtIso": initial("cancelledAtIso", now), "cancelledByUserId": initial("cancelledByUserId", a.Actor), "cancellationRefundsComplete": initial("cancellationRefundsComplete", false), "updatedUser": bson.M{"$literal": a.Actor}, "updatedDate": now, "admins": bson.M{"$literal": a.Before["admins"]}}
	if _, err = db.Collection("events").UpdateMany(ctx, filter, mongo.Pipeline{bson.D{{Key: "$set", Value: fields}}}); err != nil {
		return nil, err
	}
	if err = enqueue(ctx, db, a.ID, a.Actor); err != nil {
		return nil, err
	}
	if a.Event["generated"] != true {
		if err = suspend(ctx, db, a.ID, a.Actor, now); err != nil {
			return nil, err
		}
	}
	reason := ""
	if memberText(a.Event, "cancelledAtIso") != "" {
		reason = "already-applied"
	}
	return a.LifecycleResult(ctx, db, "cancel", reason, true)
}

func (a *EventAction) CanClearReservation() bool {
	return eventBucket(a.Event, a.Before, a.Actor) == ""
}
func (a *EventAction) LeaveResult(ctx context.Context, db *mongo.Database, slot, session string, changed, cancel bool) (bson.M, error) {
	if changed || a.CanClearReservation() {
		if err := refreshEventSlots(ctx, db, a.ID); err != nil {
			return nil, err
		}
	}
	if !changed && cancel {
		return a.LifecycleResult(ctx, db, "cancel", "", true)
	}
	event, err := JoinEventRecord(ctx, db, a.ID, false)
	if err != nil {
		return nil, err
	}
	snapshot, err := JoinSnapshot(ctx, db, a.ID)
	if err != nil {
		return nil, err
	}
	result := JoinResult(event, snapshot, a.ID, slot, "trashed", "", session, changed)
	if !changed {
		result["action"], result["reason"] = "leave", "already-applied"
		if !a.CanClearReservation() {
			result["membershipStatus"], result["reason"] = "unchanged", "leave-not-allowed"
		}
		return result, nil
	}
	result["action"] = "leave"
	result["counterDelta"] = eventCounterDelta(a.Event, eventBucket(a.Event, a.Before, a.Actor), "trash")
	return result, nil
}
