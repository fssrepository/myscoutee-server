package service

import (
	"context"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	access "github.com/fssrepository/myscoutee-server/go/domain/access/security"
	"github.com/fssrepository/myscoutee-server/go/domain/events/dto"
	"slices"
	"strings"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

type EventActionResult struct {
	Changed   bool
	Telemetry string
}

func ApplyEventRole(ctx context.Context, db *mongo.Database, id, actor, target, action string) (EventActionResult, int) {
	var result EventActionResult
	if id == "" || actor == "" || target == "" {
		return result, 200
	}
	lock := eventJoinLock(id)
	lock.Lock()
	defer lock.Unlock()
	event, err := memberResource(ctx, db, "event", id)
	if err != nil {
		return result, 503
	}
	if event == nil {
		return result, 403
	}
	members := db.Collection("activityMembers")
	rows, err := store.Find[bson.M](ctx, members, bson.M{"ownerType": "event", "ownerId": id, "userId": bson.M{"$in": bson.A{actor, target}}}, options.Find().SetProjection(bson.M{"userId": 1, "role": 1, "status": 1, "ownerType": 1}))
	if err != nil {
		return result, 503
	}
	var own, current bson.M
	for _, row := range rows {
		if row["userId"] == actor {
			own = row
		}
		if row["userId"] == target {
			current = row
		}
	}
	managers, err := eventManagers(ctx, db, "event", id, rows)
	if err != nil {
		return result, 503
	}
	admin := ticketAdmin(event, actor) || own != nil && memberStatus(own) == "accepted" && roleOf(own, event, managers) == "Admin"
	manage := admin || own != nil && memberStatus(own) == "accepted" && own["role"] == "Manager"
	accepted := current != nil && memberStatus(current) == "accepted"
	now := util.ISO(time.Now())
	patch := bson.M{"actionAtIso": now, "updatedDate": now, "updatedUser": actor}
	switch strings.ToLower(strings.TrimSpace(action)) {
	case "set-organizer-only", "set-participant":
		if actor != target || !manage {
			return result, 403
		}
		if !accepted && memberStatus(current) != "pending" {
			return result, 200
		}
		patch["organizerOnly"] = strings.EqualFold(strings.TrimSpace(action), "set-organizer-only")
	case "promote-admin":
		if actor == target || !admin || !accepted || roleOf(current, event, managers) == "Admin" {
			return result, 403
		}
		patch["role"] = "Admin"
		result.Telemetry = "event.member.admin-promoted"
	case "step-down-admin":
		if actor != target || actor == event["creatorUserId"] || !accepted || roleOf(current, event, managers) != "Admin" {
			return result, 403
		}
		patch["role"] = "Member"
		result.Telemetry = "event.member.admin-stepped-down"
	default:
		return result, 400
	}
	if result.Telemetry != "" {
		patch["status"], patch["pendingSource"], patch["requestKind"], patch["invitedByUserId"] = "accepted", nil, nil, nil
	}
	filter := bson.M{"_id": store.MongoID(memberID(current)), "status": current["status"], "role": current["role"]}
	update, err := members.UpdateOne(ctx, filter, bson.M{"$set": patch})
	if err != nil {
		return result, 503
	}
	if update.MatchedCount == 0 {
		return EventActionResult{}, 200
	}
	if result.Telemetry != "" {
		if err = reconcileParticipation(ctx, db, id, nil); err != nil {
			return result, 503
		}
	}
	if err = refreshEventMembers(ctx, db, id, true); err != nil {
		return result, 503
	}
	result.Changed = true
	return result, 200
}

// Check the latest basket under the same lock as acceptance and invitations.
func ExpirePendingCheckout(ctx context.Context, db *mongo.Database, id, uid, now string, keep func() (bool, error)) (bool, error) {
	lock := eventJoinLock(id)
	lock.Lock()
	defer lock.Unlock()
	if preserve, err := keep(); err != nil || preserve {
		return false, err
	}
	return expirePendingLocked(ctx, db, id, uid, now)
}
func DeletedMemberFields(actor, now string) bson.M {
	return bson.M{"status": "deleted", "statusBeforeSuppression": nil, "suppressionRootOwnerId": nil, "suppressedAtIso": nil, "pendingSource": nil, "requestKind": nil, "actionAtIso": now, "updatedDate": now, "updatedUser": actor}
}

func expirePendingLocked(ctx context.Context, db *mongo.Database, id, uid, now string) (bool, error) {
	members := db.Collection("activityMembers")
	filter := bson.M{"ownerType": "event", "ownerId": id, "userId": uid}
	current, err := store.One[bson.M](members.FindOne(ctx, filter))
	if err != nil || current == nil || (*current)["status"] != "pending" || invitation(*current) {
		return false, err
	}
	filter["_id"] = store.MongoID(memberID(*current))
	for _, key := range []string{"status", "pendingSource", "requestKind", "actionAtIso"} {
		filter[key] = (*current)[key]
	}
	patch := DeletedMemberFields("checkout-basket-purge", now)
	result, err := members.UpdateOne(ctx, filter, bson.M{"$set": patch})
	if err != nil || result.ModifiedCount == 0 {
		return false, err
	}
	return true, refreshEventMembers(ctx, db, id, true)
}

type EventApproval struct {
	Event                                bson.M
	At                                   string
	Expired, AwaitingPayment, Invitation bool
	Accepted, Recipients                 []string
	MemberName                           string
}

type ApprovalPayment func(context.Context, *mongo.Database, string, string, string, string) (*dto.CheckoutBasket, bool, error)
type FinalizeReservation func(context.Context, *mongo.Database, string, string, bool) error

func ApproveEventMember(ctx context.Context, db *mongo.Database, user bson.M, id, target string, check ApprovalPayment, finish FinalizeReservation) (*EventApproval, int) {
	actor := memberText(user, "userId")
	if actor == "" || id == "" || target == "" {
		return nil, 400
	}
	lock := eventJoinLock(id)
	lock.Lock()
	defer lock.Unlock()
	event, err := memberEvent(ctx, db, id, true)
	if err != nil {
		return nil, 503
	}
	if event == nil || memberText(event, "workspaceGroupId") != memberText(user, "workspaceGroupId") {
		return nil, 403
	}
	members := db.Collection("activityMembers")
	filter := bson.M{"ownerType": "event", "ownerId": id}
	rows, err := store.Find[bson.M](ctx, members, filter, options.Find().SetProjection(bson.M{"ownerType": 1, "userId": 1, "role": 1, "requestKind": 1, "status": 1, "pendingSource": 1, "actionAtIso": 1, "organizerOnly": 1}))
	if err != nil {
		return nil, 503
	}
	var current bson.M
	occupied := map[string]bool{}
	for _, row := range rows {
		uid := memberText(row, "userId")
		if uid == target {
			if current == nil {
				current = row
			}
			continue
		}
		if uid != "" && occupiesCapacity(row) {
			occupied[uid] = true
		}
	}
	ok, err := access.CanApplyEventMemberAction(ctx, db, "event.member.accept", event, actor, target, current)
	if err != nil {
		return nil, 503
	}
	if !ok {
		return nil, 403
	}
	if memberStatus(current) != "pending" || invitation(current) || memberText(current, "requestKind") == "payment" {
		return nil, 200
	}
	if tournamentAdmissionLocked(event) {
		return nil, 409
	}
	now := util.ISO(time.Now())
	basket, expired, err := check(ctx, db, target, id, memberText(current, "actionAtIso"), now)
	if err != nil {
		return nil, 503
	}
	if expired {
		if basket != nil {
			for _, item := range basket.Items {
				if item.Status == "pay" || item.ExpiresAtISO > now {
					return nil, 200
				}
			}
		}
		changed, err := expirePendingLocked(ctx, db, id, target, now)
		if err != nil {
			return nil, 503
		}
		if !changed {
			return nil, 200
		}
		return &EventApproval{Expired: true}, 200
	}
	waiting := basket != nil && basket.TotalAmount > 0 && basket.CheckoutSessionID == nil
	if limit := accounts.Count(event["capacityTotal"]); !waiting && limit > 0 && len(occupied) >= limit {
		return nil, 200
	}
	patch := bson.M{"status": "accepted", "pendingSource": nil, "requestKind": nil, "invitedByUserId": nil, "actionAtIso": now, "updatedDate": now, "updatedUser": actor}
	if waiting {
		patch["status"], patch["pendingSource"], patch["requestKind"] = "pending", "member", "payment"
	}
	filter["_id"] = store.MongoID(memberID(current))
	for _, key := range []string{"status", "pendingSource", "requestKind", "actionAtIso"} {
		filter[key] = current[key]
	}
	result, err := members.UpdateOne(ctx, filter, bson.M{"$set": patch})
	if err != nil {
		return nil, 503
	}
	if result.MatchedCount == 0 {
		return nil, 200
	}
	if finish(ctx, db, target, id, waiting) != nil || reconcileParticipation(ctx, db, id, nil) != nil || refreshEventMembers(ctx, db, id, true) != nil {
		return nil, 503
	}
	approval := &EventApproval{Event: event, At: now, AwaitingPayment: waiting}
	if waiting {
		return approval, 200
	}
	current["status"] = "accepted"
	return joinedAudience(ctx, db, approval, rows, target, false)
}

func joinedAudience(ctx context.Context, db *mongo.Database, approval *EventApproval, rows []bson.M, target string, invited bool) (*EventApproval, int) {
	approval.Invitation = invited
	event := approval.Event
	id := memberText(event, "sourceId")
	name, err := memberDisplayName(ctx, db, target)
	if err != nil {
		return nil, 503
	}
	approval.MemberName = name
	managers, err := loadEventManagers(ctx, db, id)
	if err != nil {
		return nil, 503
	}
	admins := append([]string{memberText(event, "creatorUserId")}, accounts.ProfileStrings(event["admins"])...)
	recipients := admins
	blind := strings.EqualFold(memberText(event, "blindMode"), "Blind Event")
	for _, row := range rows {
		uid := memberText(row, "userId")
		if memberStatus(row) == "accepted" {
			approval.Accepted = append(approval.Accepted, uid)
		} else if !invited || slices.Contains([]string{"deleted", "suppressed", "removed"}, memberStatus(row)) {
			continue
		}
		if role := roleOf(row, event, managers); !blind || role == "Admin" || role == "Manager" {
			recipients = append(recipients, uid)
		}
	}
	approval.Accepted = util.DistinctIDs(approval.Accepted)
	if invited || memberText(event, "parentEventId") == "" {
		for _, uid := range util.DistinctIDs(recipients) {
			if uid != target {
				approval.Recipients = append(approval.Recipients, uid)
			}
		}
	}
	return approval, 200
}

func memberDisplayName(ctx context.Context, db *mongo.Database, target string) (string, error) {
	profile, err := store.One[bson.M](db.Collection("users").FindOne(ctx, bson.M{"userId": target}, options.FindOne().SetProjection(bson.M{"name": 1})))
	if err != nil {
		return "", err
	}
	if profile != nil && memberText(*profile, "name") != "" {
		return memberText(*profile, "name"), nil
	}
	return target, nil
}

type EventMemberStatus struct {
	Event                         bson.M
	Rooms, Accepted               []string
	Name, At, Action, Description string
}

func tournamentRooms(ctx context.Context, db *mongo.Database, id string) ([]string, error) {
	var ids []string
	err := db.Collection("events").Distinct(ctx, "sourceId", bson.M{"parentEventId": id, "generated": true, "eventType": bson.Regex{Pattern: "^tournament-room$", Options: "i"}}).Decode(&ids)
	return util.DistinctIDs(ids), err
}

func ChangeEventMemberStatus(ctx context.Context, db *mongo.Database, user bson.M, id, target, action string, finish FinalizeReservation) (*EventMemberStatus, int) {
	actor := memberText(user, "userId")
	if actor == "" || id == "" || target == "" {
		return nil, 400
	}
	before, after := "accepted", "disqualified"
	change := &EventMemberStatus{Action: "disqualified", Description: "disqualified from"}
	if action == "reinstate" {
		before, after = "disqualified", "accepted"
		change.Action, change.Description = "reinstated", "reinstated to"
	} else if action != "disqualify" {
		return nil, 400
	}
	lock := eventJoinLock(id)
	lock.Lock()
	defer lock.Unlock()
	event, err := memberEvent(ctx, db, id, true)
	if err != nil {
		return nil, 503
	}
	if event == nil || memberText(event, "workspaceGroupId") != memberText(user, "workspaceGroupId") {
		return nil, 403
	}
	members := db.Collection("activityMembers")
	filter := bson.M{"ownerType": "event", "ownerId": id, "userId": target}
	var current bson.M
	if err = members.FindOne(ctx, filter).Decode(&current); err != nil && err != mongo.ErrNoDocuments {
		return nil, 503
	}
	allowed, err := access.CanApplyEventMemberAction(ctx, db, "event.member."+action, event, actor, target, current)
	if err != nil {
		return nil, 503
	}
	if !allowed {
		return nil, 403
	}
	if current == nil || memberStatus(current) != before {
		return nil, 200
	}
	change.Name, err = memberDisplayName(ctx, db, target)
	if err != nil {
		return nil, 503
	}
	change.Event = event
	change.At = util.ISO(time.Now())
	patch := bson.M{"$set": bson.M{"status": after, "pendingSource": nil, "requestKind": nil, "invitedByUserId": nil, "actionAtIso": change.At, "updatedDate": change.At, "updatedUser": actor}}
	filter["_id"], filter["status"] = current["_id"], current["status"]
	saved, err := members.UpdateOne(ctx, filter, patch)
	if err != nil {
		return nil, 503
	}
	if saved.MatchedCount == 0 {
		return nil, 409
	}
	rooms, err := tournamentRooms(ctx, db, id)
	if err != nil {
		return nil, 503
	}
	if len(rooms) > 0 {
		roomFilter := bson.M{"ownerType": "event", "ownerId": bson.M{"$in": rooms}, "userId": target, "status": before}
		if err = members.Distinct(ctx, "ownerId", roomFilter).Decode(&change.Rooms); err != nil {
			return nil, 503
		}
		if len(change.Rooms) > 0 {
			if _, err = members.UpdateMany(ctx, roomFilter, patch); err != nil {
				return nil, 503
			}
			for _, room := range change.Rooms {
				if refreshEventMembers(ctx, db, room, false) != nil {
					return nil, 503
				}
			}
		}
	}
	if after == "accepted" && finish(ctx, db, target, id, false) != nil {
		return nil, 503
	}
	if reconcileParticipation(ctx, db, id, nil) != nil {
		return nil, 503
	}
	snapshot, err := memberSnapshot(ctx, db, "event", id, true)
	if err != nil || saveEventMembers(ctx, db, id, true, snapshot) != nil {
		return nil, 503
	}
	change.Accepted, _ = snapshot["acceptedMemberUserIds"].([]string)
	return change, 200
}
