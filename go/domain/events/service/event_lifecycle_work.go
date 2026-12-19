package service

import (
	"context"
	"errors"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	notify "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/api"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	"github.com/fssrepository/myscoutee-server/go/common/delivery/lifecycle"
	access "github.com/fssrepository/myscoutee-server/go/domain/access/security"
	"github.com/fssrepository/myscoutee-server/go/domain/events/document"
	"slices"
	"strings"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

// These effects also consume event data. Inject their existing services to avoid cyclic package imports.
type EventLifecycleWork struct {
	Outbox    *jobs.Outbox
	Reminders func(context.Context, *mongo.Database, bson.M, string) error
	Project   func(context.Context, *mongo.Database, string, string, int64, bool, string) error
	Schedule  func(context.Context, *mongo.Database, string, bson.M) error
	Enqueue   func(context.Context, *mongo.Database, string, string) error
	Refresh   func(context.Context, *mongo.Database, string) error
}

func EnsureLifecycleIndex(ctx context.Context, db *mongo.Database) error {
	return lifecycle.EnsureIndex(ctx, db.Collection("events"))
}
func eventRevision(value any) int64 { return lifecycle.Revision(value) }

func (w EventLifecycleWork) Deliver(ctx context.Context, db *mongo.Database, event bson.M) error {
	source := field(event, "sourceId")
	pending, _ := event["lifecycleWork"].(bson.A)
	for _, item := range pending {
		work, _ := item.(bson.M)
		key := field(work, "id")
		if key == "" {
			return errors.New("missing lifecycle delivery id")
		}
		// Profile changes are delivered by the database's configured worker.
		profile := work["profileStatus"] == true
		if profile && w.Outbox == nil {
			continue
		}
		revision := eventRevision(work["revision"])
		if err := w.Project(ctx, db, "event", source, revision, work["available"] == true, field(work, "attachmentReason")); err != nil {
			return err
		}
		if profile {
			if raw := work["notification"]; raw != nil {
				data, err := bson.Marshal(raw)
				if err != nil {
					return err
				}
				var notice notify.NotificationIntent
				if err = bson.Unmarshal(data, &notice); err != nil {
					return err
				}
				box := *w.Outbox
				box.Group = field(event, "workspaceGroupId")
				if _, err = box.EnqueueOnce(ctx, "event-lifecycle:"+key, notice); err != nil {
					return err
				}
			}
		} else {
			if field(work, "notificationReason") != "" {
				if err := w.Schedule(ctx, db, source, work); err != nil {
					return err
				}
			}
			if err := w.Enqueue(ctx, db, source, field(work, "actor")); err != nil {
				return err
			}
			if err := w.Refresh(ctx, db, source); err != nil {
				return err
			}
		}
		err := lifecycle.Complete(ctx, db.Collection("events"), event["_id"], key)
		if err != nil {
			return err
		}
	}
	return nil
}

func (w EventLifecycleWork) Recovery() lifecycle.Recovery {
	return lifecycle.Recovery{Name: "EventLifecycleWork", Collection: "events", Projection: bson.M{"sourceId": 1, "workspaceGroupId": 1, "lifecycleWork": 1}, Deliver: w.Deliver}
}

type lifecyclePlan struct {
	silent                               bool
	available                            bool
	attachmentReason, notificationReason any
	audience                             []string
}

func (a *EventAction) saveLifecycle(ctx context.Context, db *mongo.Database, w EventLifecycleWork, plan lifecyclePlan, patch func(bson.M, string) bson.M) int {
	if code := a.persistLifecycle(ctx, db, w, plan, patch); code != 200 || plan.silent {
		return code
	}
	return a.DeliverLifecycle(ctx, db, w)
}

// Save the delivery on the preferred copy with the same version check as the event change.
func (a *EventAction) persistLifecycle(ctx context.Context, db *mongo.Database, w EventLifecycleWork, plan lifecyclePlan, patch func(bson.M, string) bson.M) int {
	events := db.Collection("events")
	rows, err := store.Find[bson.M](ctx, events, bson.M{"sourceId": a.ID, "workspaceGroupId": a.Event["workspaceGroupId"]})
	if err != nil {
		return 503
	}
	now := util.ISO(time.Now())
	writes := []mongo.WriteModel{}
	var primary bson.M
	for _, row := range rows {
		revision := eventRevision(row["version"]) + 1
		if row["_id"] == a.Event["_id"] {
			primary = row
		}
		fields := patch(row, now)
		if len(fields) == 0 {
			continue
		}
		fields["version"], fields["updatedDate"], fields["updatedUser"] = revision, now, a.Actor
		if _, ok := fields["admins"]; !ok {
			fields["admins"] = a.Before["admins"]
		}
		update := bson.M{"$set": fields}
		if row["_id"] == a.Event["_id"] {
			if !plan.silent {
				pending, _ := row["lifecycleWork"].(bson.A)
				if len(pending) >= 32 {
					return 503
				}
				audience := plan.audience
				if audience == nil {
					audience = []string{}
				}
				work := bson.M{"id": util.UUID(), "revision": revision, "actor": a.Actor, "available": plan.available, "attachmentReason": plan.attachmentReason, "notificationReason": plan.notificationReason, "title": row["title"], "audience": audience}
				fields["lifecycleWork"] = append(pending, work)
			}
		}
		filter := bson.M{"_id": row["_id"], "version": row["version"]}
		writes = append(writes, mongo.NewUpdateOneModel().SetFilter(filter).SetUpdate(update))
	}
	if primary == nil || len(writes) == 0 {
		return 409
	}
	result, err := events.BulkWrite(ctx, writes)
	if err != nil {
		return 503
	}
	if result.MatchedCount != int64(len(writes)) {
		return 409
	}
	if plan.silent {
		if err = w.Enqueue(ctx, db, a.ID, a.Actor); err != nil {
			return 503
		}
		return 200
	}
	return 200
}

func (a *EventAction) DeliverLifecycle(ctx context.Context, db *mongo.Database, w EventLifecycleWork) int {
	var primary bson.M
	err := db.Collection("events").FindOne(ctx, bson.M{"_id": a.Event["_id"]}).Decode(&primary)
	if err != nil {
		return 503
	}
	if err = w.Reminders(ctx, db, primary, a.Actor); err != nil {
		return 503
	}
	if err = w.Deliver(ctx, db, primary); err != nil {
		return 503
	}
	if err = w.Refresh(ctx, db, a.ID); err != nil {
		return 503
	}
	return 200
}

func (a *EventAction) Restore(ctx context.Context, db *mongo.Database, user bson.M, w EventLifecycleWork) (bson.M, *EventApproval, int) {
	changed := false
	var joined *EventApproval
	reason := ""
	if !a.Admin {
		var code int
		changed, joined, code = a.RestoreParticipation(ctx, db)
		if code != 200 {
			return nil, nil, code
		}
		if !changed {
			reason = "restore-unavailable"
		}
	} else if allowed, err := access.EventMemberAllowed(ctx, db, "event.restore", a.ID, user); err != nil {
		return nil, nil, 503
	} else if !allowed {
		reason = "forbidden"
	} else {
		changed = StoredStatus(a.Event) == "T" || a.Event["isTrashed"] == true
		if !changed {
			reason = "already-applied"
		}
		if code := a.saveLifecycle(ctx, db, w, lifecyclePlan{available: true}, func(row bson.M, now string) bson.M {
			return bson.M{"status": restoreEventStatus(field(row, "statusBeforeSuppression")), "statusBeforeSuppression": nil, "trashedAtIso": nil}
		}); code != 200 {
			return nil, nil, code
		}
	}
	event, err := JoinEventRecord(ctx, db, a.ID, false)
	if err != nil {
		return nil, nil, 503
	}
	snapshot, err := JoinSnapshot(ctx, db, a.ID)
	if err != nil {
		return nil, nil, 503
	}
	membership := "unchanged"
	if changed {
		switch {
		case joinHas(snapshot, "acceptedMemberUserIds", a.Actor):
			membership = "accepted"
		case joinHas(snapshot, "pendingMemberUserIds", a.Actor):
			membership = "pending"
		case joinHas(snapshot, "invitedMemberUserIds", a.Actor):
			membership = "invited"
		default:
			membership = "restored"
		}
	}
	result := JoinResult(event, snapshot, a.ID, "", membership, "", "", changed)
	result["action"] = "restore"
	if reason != "" {
		result["reason"] = reason
	}
	if changed {
		result["counterDelta"] = eventCounterDelta(event, "trash", eventBucket(event, snapshot, a.Actor))
	}
	return result, joined, 200
}

func (a *EventAction) lifecycleAudience(ctx context.Context, db *mongo.Database, acceptedOnly bool) ([]string, error) {
	var ids []string
	keys := []string{"acceptedMemberUserIds"}
	if !acceptedOnly {
		keys = append(keys, "pendingMemberUserIds", "invitedMemberUserIds", "pendingRequestMemberUserIds")
	}
	for _, key := range keys {
		members, _ := a.Before[key].([]string)
		ids = append(ids, members...)
	}
	if !acceptedOnly {
		resources, err := EventResourceRecords(ctx, db, a.ID)
		if err != nil {
			return nil, err
		}
		for _, record := range resources {
			ids = append(ids, field(record, "assetOwnerUserId"))
			for _, group := range resourceMap(record, "assetSettingsByType") {
				byID, _ := group.(bson.M)
				for _, settings := range byID {
					d, _ := settings.(bson.M)
					ids = append(ids, field(d, "addedByUserId"))
				}
			}
			for _, group := range resourceMap(record, "supplyContributionEntriesByAssetId") {
				entries, _ := group.(bson.A)
				for _, entry := range entries {
					d, _ := entry.(bson.M)
					ids = append(ids, field(d, "userId"))
				}
			}
		}
	}
	return slices.DeleteFunc(util.DistinctIDs(ids), func(s string) bool { return s == a.Actor }), nil
}

func (a *EventAction) TrashAsOrganizer(ctx context.Context, db *mongo.Database, user bson.M, demo bool, w EventLifecycleWork, cancel func() int) (bson.M, int) {
	allowed, err := access.EventMemberAllowed(ctx, db, "event.delete", a.ID, user)
	if err != nil {
		return nil, 503
	}
	if !a.Admin || !allowed {
		result, err := a.LifecycleResult(ctx, db, "trash", "forbidden", false)
		if err != nil {
			return nil, 503
		}
		return result, 200
	}
	changed := StoredStatus(a.Event) != "T"
	if code := cancel(); code != 200 {
		return nil, code
	}
	audience, err := a.lifecycleAudience(ctx, db, false)
	if err != nil {
		return nil, 503
	}
	mode := "REAL"
	if demo {
		mode = "DEMO"
	}
	plan := lifecyclePlan{attachmentReason: "trashed", notificationReason: "deleted", audience: audience}
	code := a.saveLifecycle(ctx, db, w, plan, func(row bson.M, now string) bson.M {
		fields := bson.M{"status": "T", "trashedAtIso": now}
		if status := StoredStatus(row); status != "T" {
			fields["statusBeforeSuppression"] = status
		}
		if field(row, "cancelledAtIso") == "" {
			fields["cancelledAtIso"], fields["cancelledByUserId"], fields["cancellationSessionMode"], fields["cancellationRefundsComplete"] = now, a.Actor, mode, false
		}
		return fields
	})
	if code != 200 {
		return nil, code
	}
	result, err := a.LifecycleResult(ctx, db, "trash", "", changed)
	if err != nil {
		return nil, 503
	}
	if changed {
		result["counterDelta"] = eventCounterDelta(a.Event, eventBucket(a.Event, a.Before, a.Actor), "trash")
	}
	return result, 200
}

func (a *EventAction) UpdateChatStatus(ctx context.Context, db *mongo.Database, status string) error {
	_, err := db.Collection("chats").UpdateMany(ctx, bson.M{"eventId": a.ID, "ownerStatus": bson.M{"$ne": status}}, bson.M{"$set": bson.M{"ownerStatus": status, "revision": time.Now().UnixMilli()}})
	return err
}
func (a *EventAction) PublicationResult(ctx context.Context, db *mongo.Database, w EventLifecycleWork, action string, changed bool) (bson.M, int) {
	if reconcileParticipation(ctx, db, a.ID, nil) != nil || w.Refresh(ctx, db, a.ID) != nil {
		return nil, 503
	}
	after, err := JoinEventRecord(ctx, db, a.ID, false)
	if err != nil {
		return nil, 503
	}
	snapshot, err := JoinSnapshot(ctx, db, a.ID)
	if err != nil {
		return nil, 503
	}
	result := JoinResult(after, snapshot, a.ID, "", strings.ToLower(StoredStatus(after)), "", "", changed)
	result["action"] = action
	if changed {
		result["counterDelta"] = eventActivityTransition(a.Event, after, eventBucket(a.Event, a.Before, a.Actor), eventBucket(after, snapshot, a.Actor), false)
	}
	return result, 200
}
func (a *EventAction) Unpublish(ctx context.Context, db *mongo.Database, user bson.M, w EventLifecycleWork) (bson.M, int) {
	allowed, err := access.EventMemberAllowed(ctx, db, "event.unpublish", a.ID, user)
	if err != nil {
		return nil, 503
	}
	if !allowed || !a.Admin {
		return nil, 403
	}
	changed := StoredStatus(a.Event) != "DR"
	plan := lifecyclePlan{silent: !changed, attachmentReason: "unpublished", notificationReason: "under-review"}
	if changed {
		plan.audience, err = a.lifecycleAudience(ctx, db, false)
		if err != nil {
			return nil, 503
		}
	}
	if code := a.saveLifecycle(ctx, db, w, plan, func(row bson.M, now string) bson.M { return bson.M{"status": "DR"} }); code != 200 {
		return nil, code
	}
	if changed && a.UpdateChatStatus(ctx, db, "DR") != nil {
		return nil, 503
	}
	return a.PublicationResult(ctx, db, w, "unpublish", changed)
}

func (a *EventAction) PreparePublication(ctx context.Context, db *mongo.Database, user bson.M, effects ReopeningEffects) (bson.M, int) {
	allowed, err := access.EventMemberAllowed(ctx, db, "event.publish", a.ID, user)
	if err != nil {
		return nil, 503
	}
	if !allowed || !a.Admin {
		return nil, 403
	}
	if field(a.Event, "cancelledAtIso") == "" {
		return nil, 200
	}
	if StoredStatus(a.Event) != "DR" || a.Event["cancellationRefundsComplete"] != true {
		result, err := a.LifecycleResult(ctx, db, "publish", "event-cancellation-pending", false)
		if err != nil {
			return nil, 503
		}
		return result, 200
	}
	if err = a.RetireCancelledParticipation(ctx, db, effects); err != nil {
		return nil, 503
	}
	return nil, 200
}

func firstTournamentStage(items bson.A) bson.M {
	if len(items) == 0 {
		return nil
	}
	first, _ := items[0].(bson.M)
	// With no incoming capacity, group sizing alone cannot start a tournament.
	if !document.IsTournamentStage(first) || !document.HasLeaderboard(first) && accounts.Count(first["capacityMax"]) <= 0 {
		return nil
	}
	return first
}

func publicationFields(row bson.M, now string, reopening bool) bson.M {
	fields := bson.M{"status": "A"}
	if reopening {
		fields["cancelledAtIso"], fields["cancelledByUserId"], fields["cancellationSessionMode"] = nil, nil, nil
		fields["cancellationRefundsComplete"], fields["refundEligibleUserIds"] = false, bson.A{}
	}
	stages, _ := row["subEvents"].(bson.A)
	if stages == nil {
		stages = bson.A{}
	}
	if stage := firstTournamentStage(stages); stage != nil && document.StageStatus(stage) == "A" {
		stage["stageStatus"], stage["stageStatusReason"], stage["stageStatusUpdatedAt"] = "RS", "awaiting-tournament-start", now
		stage["stageFinalizedAt"], stage["stageFinalizedByUserId"] = nil, nil
		stage["stageResultRevision"] = max(0, accounts.Count(stage["stageResultRevision"]))
	}
	fields["subEvents"], fields["currentStage"] = stages, document.TournamentCurrentStage(stages)
	return fields
}

func (a *EventAction) SavePublication(ctx context.Context, db *mongo.Database, w EventLifecycleWork, changed bool) int {
	plan := lifecyclePlan{silent: !changed, available: true, notificationReason: "modified"}
	if changed {
		firstChat := false
		if joinHas(a.Before, "acceptedMemberUserIds", a.Actor) {
			err := db.Collection("chats").FindOne(ctx, bson.M{"ownerUserId": a.Actor, "id": a.ID}, options.FindOne().SetProjection(bson.M{"_id": 1})).Err()
			if err != nil && err != mongo.ErrNoDocuments {
				return 503
			}
			firstChat = err == mongo.ErrNoDocuments
		}
		audience, err := a.lifecycleAudience(ctx, db, firstChat)
		if err != nil {
			return 503
		}
		plan.audience = audience
	}
	reopening := field(a.Event, "cancelledAtIso") != ""
	return a.persistLifecycle(ctx, db, w, plan, func(row bson.M, now string) bson.M { return publicationFields(row, now, reopening) })
}

func (a *EventAction) TakeOver(ctx context.Context, db *mongo.Database, user bson.M, w EventLifecycleWork) int {
	allowed, err := access.EventMemberAllowed(ctx, db, "event.takeover", a.ID, user)
	if err != nil {
		return 503
	}
	if !allowed {
		return 403
	}
	// The service requires an accepted admin or creator even when the policy admits a manager.
	if !a.Admin {
		return 200
	}
	admins, _ := a.Before["admins"].([]string)
	return a.saveLifecycle(ctx, db, w, lifecyclePlan{available: true}, func(row bson.M, now string) bson.M {
		if StoredStatus(row) != "UR" {
			return nil
		}
		status := field(row, "statusBeforeSuppression")
		if status != "DR" && status != "T" {
			status = "A"
		}
		return bson.M{"status": status, "statusBeforeSuppression": nil, "trashedAtIso": nil, "admins": util.DistinctIDs(append(admins, memberText(row, "creatorUserId")))}
	})
}
