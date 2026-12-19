package service

import (
	"cmp"
	"context"
	"github.com/fssrepository/myscoutee-server/go/domain/events/document"
	repo "github.com/fssrepository/myscoutee-server/go/domain/payments/repository"
	"slices"
	"strings"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	notify "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/api"
	notifications "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	access "github.com/fssrepository/myscoutee-server/go/domain/access/security"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

func tournamentAdmissionLocked(event bson.M) bool {
	stages, _ := event["subEvents"].(bson.A)
	for _, v := range stages {
		s, _ := v.(bson.M)
		if !document.IsTournamentStage(s) {
			continue
		}
		return slices.Contains([]string{"A", "SR", "F", "S"}, strings.ToUpper(memberText(s, "stageStatus")))
	}
	return false
}

func recordFull(event bson.M) bool {
	if slotParent(event) {
		slots, _ := event["upcomingSlots"].(bson.A)
		return slotParentFull(slots)
	}

	total := accounts.Count(event["capacityTotal"])
	return event["full"] == true || total > 0 && max(accounts.Count(event["acceptedMembers"]), len(util.DistinctIDs(accounts.ProfileStrings(event["acceptedMemberUserIds"])))) >= total
}

func paymentPending(ctx context.Context, db *mongo.Database, id, uid string) (bool, error) {
	filter := repo.BasketFilter(id, repo.DisplayStates)
	filter["userId"] = uid
	filter["expiresAtIso"] = bson.M{"$type": "string", "$ne": ""}
	var row bson.M
	err := db.Collection(repo.BasketItems).FindOne(ctx, filter, options.FindOne().SetProjection(bson.M{"expiresAtIso": 1}).SetSort(repo.BasketOrder)).Decode(&row)
	if err == mongo.ErrNoDocuments {
		return false, nil
	}
	if err != nil {
		return false, err
	}
	end := util.ParseInstant(memberText(row, "expiresAtIso"))
	return end != nil && end.After(time.Now()), nil
}

func pendingKind(ctx context.Context, db *mongo.Database, event, current bson.M, admins []string, uid, requested string) (string, error) {
	if requested == "waitlist" || recordFull(event) {
		return "waitlist", nil
	}
	id, inviter := memberText(event, "sourceId"), memberText(current, "invitedByUserId")
	pending := memberStatus(current) == "pending"
	if pending && current["requestKind"] == "payment" {
		active, err := paymentPending(ctx, db, id, uid)
		if err != nil || active {
			return "payment", err
		}
	}
	approval := requested == "approval" || event["approvalRequired"] == true && (current == nil || memberStatus(current) != "accepted")
	if pending && (invitation(current) || current["eventVipInvitation"] == true && memberText(current, "eventVipAcceptedAtIso") != "") {
		var host bson.M
		if inviter != "" {
			err := db.Collection("activityMembers").FindOne(ctx, bson.M{"ownerType": "event", "ownerId": id, "userId": inviter, "status": "accepted", "role": "Admin"}).Decode(&host)
			if err != nil && err != mongo.ErrNoDocuments {
				return "", err
			}
		}
		if invitation(current) {
			approval = inviter != "" && host == nil && !slices.Contains(admins, inviter)
		} else if host != nil {
			approval = false
		}
	}
	if approval {
		return "approval", nil
	}
	if current["requestKind"] == "payment" {
		return "payment", nil
	}
	return "join", nil
}

// A shared link has neither a confirmed booking nor a slot. The caller can only request admission.
func RequestSharedJoin(ctx context.Context, db *mongo.Database, user bson.M, id string, outbox notify.NotificationDelivery) (bool, int) {
	uid := memberText(user, "userId")
	best, err := preferredRecord(ctx, db, id)
	if err != nil {
		return false, 503
	}
	if best == nil || best["workspaceGroupId"] != user["workspaceGroupId"] {
		return false, 403
	}
	var event bson.M
	events := db.Collection("events")
	err = events.FindOne(ctx, bson.M{"_id": store.MongoID(memberID(best))}).Decode(&event)
	if err != nil {
		return false, 503
	}
	if memberText(event, "cancelledAtIso") != "" {
		return false, 409
	}
	if uid == "" || event["creatorUserId"] == uid {
		return false, 403
	}
	allowed, err := access.EventMemberAllowed(ctx, db, "event.join", id, user)
	if err != nil {
		return false, 503
	}
	if !allowed {
		return false, 403
	}
	return applyJoin(ctx, db, user, event, outbox, nil)
}

// A shared invitation and a confirmed checkout use the same membership write.
// Only a checkout can ask for immediate acceptance.
type joinDecision struct {
	accept   bool
	kind     string
	accepted bool
	promoted []string
	notice   *EventApproval
}

func joinAtCapacity(event bson.M, rows []bson.M, uid string) bool {
	capacity := accounts.Count(event["capacityTotal"])
	if capacity <= 0 {
		return false
	}
	occupied := map[string]bool{}
	for _, row := range rows {
		if other := memberText(row, "userId"); other != "" && other != uid && occupiesCapacity(row) {
			occupied[other] = true
		}
	}
	return len(occupied) >= capacity
}

func applyJoin(ctx context.Context, db *mongo.Database, user, event bson.M, outbox notify.NotificationDelivery, decision *joinDecision) (bool, int) {
	uid, id := memberText(user, "userId"), memberText(event, "sourceId")
	events := db.Collection("events")
	lock := eventJoinLock(id)
	lock.Lock()
	defer lock.Unlock()
	members := db.Collection("activityMembers")
	filter := bson.M{"ownerType": "event", "ownerId": id, "userId": uid}
	var current bson.M
	err := members.FindOne(ctx, filter).Decode(&current)
	if err != nil && err != mongo.ErrNoDocuments {
		return false, 503
	}
	state := memberStatus(current)
	if current != nil && state == "accepted" {
		if decision != nil {
			decision.accepted = true
		}
		return false, 200
	}
	if tournamentAdmissionLocked(event) {
		if decision != nil {
			return false, 200
		}
		return false, 403
	}
	suppressed := state == "suppressed"
	if suppressed && (!slices.Contains([]string{"accepted", "pending", "I"}, memberText(current, "statusBeforeSuppression")) || memberText(current, "suppressionRootOwnerId") == "") {
		return false, 200
	}
	admins := append([]string{memberText(event, "creatorUserId")}, accounts.ProfileStrings(event["admins"])...)
	kind := ""
	accept := decision != nil && decision.accept
	var rows []bson.M
	if decision == nil {
		kind, err = pendingKind(ctx, db, event, current, admins, uid, "")
		if err != nil {
			return false, 503
		}
	} else {
		kind = decision.kind
		if kind != "waitlist" && kind != "approval" {
			kind = "join"
			if current["requestKind"] == "payment" {
				kind = "payment"
			}
		}
	}
	if accept {
		rows, err = store.Find[bson.M](ctx, members, bson.M{"ownerType": "event", "ownerId": id}, options.Find().SetProjection(bson.M{"ownerType": 1, "userId": 1, "role": 1, "status": 1, "pendingSource": 1, "requestKind": 1, "organizerOnly": 1}))
		if err != nil {
			return false, 503
		}
		if joinAtCapacity(event, rows, uid) {
			accept, kind = false, "waitlist"
		}
	}
	now := util.ISO(time.Now())
	next := bson.M{"ownerType": "event", "ownerId": id, "userId": uid, "status": "pending", "pendingSource": "member", "requestKind": kind,
		"actionAtIso": now, "updatedDate": now, "updatedUser": uid, "metAtIso": cmp.Or(memberText(current, "metAtIso"), now), "metWhere": memberText(current, "metWhere"),
		"statusBeforeSuppression": nil, "suppressionRootOwnerId": nil, "suppressedAtIso": nil}
	role := memberText(current, "role")
	if role != "Admin" && role != "Manager" {
		managers, err := loadEventManagers(ctx, db, id)
		if err != nil {
			return false, 503
		}
		role = roleOf(next, event, managers)
	}
	next["role"] = role
	if accept {
		next["status"], next["pendingSource"], next["requestKind"] = "accepted", nil, nil
	}
	resolving := (state == "pending" || state == "I") && invitation(current)
	if resolving {
		acceptVIP(next, current, event["pricing"], now)
	} else if current == nil || state != "pending" {
		issueVIP(next, current, false, nil, now)
	}
	if current["eventVipInvitation"] != true || next["eventVipInvitation"] == false {
		next["invitedByUserId"] = nil
	}
	if current == nil {
		next["_id"], next["syncKey"], next["createdDate"], next["createdUser"] = bson.NewObjectID(), util.UUID(), now, uid
		_, err = members.InsertOne(ctx, next)
	} else {
		filter["_id"], filter["status"] = store.MongoID(memberID(current)), current["status"]
		saved, e := members.UpdateOne(ctx, filter, bson.M{"$set": next})
		if e == nil && saved.MatchedCount != 1 {
			return false, 409
		}
		err = e
	}
	if mongo.IsDuplicateKeyError(err) {
		return false, 409
	}
	if err != nil {
		return false, 503
	}
	if suppressed && StoredStatus(event) != "T" {
		overlay := bson.M{"sourceId": id, "ownerUserId": uid, "status": "T", "statusBeforeSuppression": bson.M{"$type": "string", "$ne": ""}}
		restore := bson.M{"$cond": bson.A{bson.M{"$eq": bson.A{"$statusBeforeSuppression", "DR"}}, "DR", "A"}}
		_, err = events.UpdateMany(ctx, overlay, mongo.Pipeline{{{Key: "$set", Value: bson.M{"status": restore, "statusBeforeSuppression": nil, "trashedAtIso": nil, "updatedDate": now, "updatedUser": bson.M{"$literal": uid}}}}})
		if err != nil {
			return false, 503
		}
	}
	if err = SyncParticipation(ctx, db, id, uid); err != nil {
		return false, 503
	}
	if accept {
		waitlist, err := refreshWithWaitlist(ctx, db, event, true, outbox)
		if err != nil {
			return false, 503
		}
		decision.promoted = waitlist.promoted
	} else if err = refreshEventMembers(ctx, db, id, true); err != nil {
		return false, 503
	}
	priorApproval := state == "pending" && !invitation(current) && current["requestKind"] != "payment"
	if !accept && !priorApproval && kind != "payment" && notifyJoinRequestChanged(ctx, outbox, event, user, admins, now, false) != nil {
		return false, 503
	}
	if resolving {
		inbox := notifications.Inbox{DB: db, Recipient: cmp.Or(memberText(user, "accountUserId"), uid)}
		if inbox.MarkEventInvitationResolved(ctx, id) != nil {
			return false, 503
		}
	}
	if accept {
		decision.accepted = true
		code := 200
		decision.notice, code = joinedAudience(ctx, db, &EventApproval{Event: event, At: now}, append(rows, next), uid, resolving)
		if code != 200 {
			return false, code
		}
	}
	return true, 200
}

// JoinPlan snapshots admission before the checkout basket is changed.
type JoinPlan struct {
	Event, Slot, Before bson.M
	InitialResult       bson.M
	Kind                string
	Pending             bool
}

type JoinOutcome struct {
	Result   bson.M
	Notices  []*EventApproval
	Changed  []string
	Promoted []string
	Booking  bson.M
}

func eventRecordRank(row bson.M) int {
	v := 0
	if owner := memberText(row, "ownerUserId"); owner != "" && owner == memberText(row, "creatorUserId") {
		v += 2
	}
	if row["status"] != "T" && row["isTrashed"] != true {
		v++
	}
	return v
}

func JoinEventRecord(ctx context.Context, db *mongo.Database, id string, slot bool) (bson.M, error) {
	if id == "" {
		return nil, nil
	}
	filter := bson.M{"sourceId": id}
	if slot {
		filter["status"] = "A"
	}
	rows, err := store.Find[bson.M](ctx, db.Collection("events"), filter, options.Find().SetProjection(bson.M{
		"sourceId": 1, "workspaceGroupId": 1, "creatorUserId": 1, "ownerUserId": 1, "parentEventId": 1, "admins": 1, "title": 1, "location": 1, "updatedDate": 1, "createdDate": 1, "imageUrl": 1, "blindMode": 1, "avatar": 1,
		"cancelledAtIso": 1, "cancellationRefundsComplete": 1, "visibility": 1, "autoInviter": 1, "status": 1, "generated": 1, "eventType": 1, "isTrashed": 1, "published": 1, "slotsEnabled": 1, "slotTemplates": 1, "upcomingSlots": 1,
		"startAtIso": 1, "endAtIso": 1, "approvalRequired": 1, "pricing": 1, "subEvents": 1, "acceptedMemberUserIds": 1, "acceptedMembers": 1, "pendingMembers": 1, "capacityTotal": 1, "full": 1}))
	if err != nil {
		return nil, err
	}
	var best bson.M
	for _, row := range rows {
		if slot {
			if GeneratedSlot(row) {
				return row, nil
			}
			continue
		}
		if best == nil || eventRecordRank(row) > eventRecordRank(best) || eventRecordRank(row) == eventRecordRank(best) && accounts.Count(row["acceptedMembers"]) >= accounts.Count(best["acceptedMembers"]) {
			best = row
		}
	}
	return best, nil
}

func joinHas(snapshot bson.M, key, uid string) bool {
	ids, _ := snapshot[key].([]string)
	return slices.Contains(ids, uid)
}
func JoinSnapshot(ctx context.Context, db *mongo.Database, id string) (bson.M, error) {
	return memberSnapshot(ctx, db, "event", id, true)
}
func JoinRecordFull(row bson.M) bool { return recordFull(row) }

func JoinResult(event, snapshot bson.M, source, slot, membership, reason, session string, changed bool) bson.M {
	accepted, pending, capacity := accounts.Count(snapshot["acceptedMembers"]), accounts.Count(snapshot["pendingMembers"]), accounts.Count(snapshot["capacityTotal"])
	full := event["full"] == true || capacity > 0 && accepted >= capacity
	if slotParent(event) {
		full = recordFull(event)
	}
	row := bson.M{"sourceId": source, "slotSourceId": nil, "action": "join", "membershipStatus": membership, "pendingReason": nil, "acceptedMembers": accepted, "pendingMembers": pending, "capacityTotal": max(accepted, capacity), "full": full, "paymentSessionId": nil, "changed": changed, "reason": nil, "counterDelta": nil, "paymentStatus": nil, "paymentUrl": nil}
	if slot != "" {
		row["slotSourceId"] = slot
	}
	if session != "" {
		row["paymentSessionId"] = session
	}
	if reason == "waitlist" || reason == "approval" {
		row["pendingReason"] = reason
	}
	return row
}

func eventBucket(event, snapshot bson.M, uid string) string {
	bucket := ""
	switch {
	case joinHas(snapshot, "invitedMemberUserIds", uid):
		bucket = "invitations"
	case memberText(event, "creatorUserId") == uid || joinHas(snapshot, "admins", uid):
		bucket = "hosting"
	case joinHas(snapshot, "pendingMemberUserIds", uid) || joinHas(snapshot, "pendingRequestMemberUserIds", uid):
		bucket = "pending"
	case joinHas(snapshot, "acceptedMemberUserIds", uid):
		bucket = "active"
	}
	if bucket != "" && (event["status"] == "T" || event["isTrashed"] == true) {
		return "trash"
	}
	return bucket
}

func joinCounterDelta(event, before, after bson.M, uid string) bson.M {
	return eventCounterDelta(event, eventBucket(event, before, uid), eventBucket(event, after, uid))
}
func eventCounterDelta(event bson.M, prev, next string) bson.M {
	return eventActivityTransition(event, event, prev, next, false)
}
func eventActivityTransition(before, after bson.M, prev, next string, chatAdded bool) bson.M {
	wasDraft := prev == "hosting" && (before["published"] == false || StoredStatus(before) != "A")
	draft := next == "hosting" && (after["published"] == false || StoredStatus(after) != "A")
	if prev == next && wasDraft == draft && !chatAdded {
		return nil
	}
	counts := bson.M{"all": nil, "active": nil, "pending": nil, "invitations": nil, "hosting": nil, "drafts": nil, "trash": nil}
	if prev != next && prev != "" {
		counts[prev] = -1
	}
	if prev != next && next != "" {
		counts[next] = 1
	}
	if (prev == "" || prev == "trash") != (next == "" || next == "trash") {
		if next == "" || next == "trash" {
			counts["all"] = -1
		} else {
			counts["all"] = 1
		}
	}
	if wasDraft != draft {
		counts["drafts"] = -1
		if draft {
			counts["drafts"] = 1
		}
	}
	var chats, chat, event any
	if prev != next || wasDraft != draft {
		event = counts
	}
	if chatAdded {
		chats = 1
		chat = bson.M{"all": 1, "event": 1, "subEvent": nil, "group": nil, "service": nil, "appSupport": nil}
	}
	return bson.M{"game": nil, "chats": chats, "invitations": counts["invitations"], "events": counts["active"], "hosting": counts["hosting"], "cars": nil, "accommodation": nil, "supplies": nil, "tickets": nil, "contacts": nil, "feedback": nil, "chat": chat, "event": event, "asset": nil, "feedbackCounts": nil, "adminJobs": nil, "adminMetrics": nil, "notifications": nil}
}

func PrepareJoin(ctx context.Context, db *mongo.Database, user bson.M, source, slot, session, requested string) (*JoinPlan, int) {
	uid := memberText(user, "userId")
	event, err := JoinEventRecord(ctx, db, source, false)
	if err != nil {
		return nil, 503
	}
	if event == nil || uid == "" {
		return nil, 404
	}
	if event["workspaceGroupId"] != user["workspaceGroupId"] {
		return nil, 403
	}
	if memberText(event, "cancelledAtIso") != "" {
		return nil, 409
	}
	allowed, err := access.EventMemberAllowed(ctx, db, "event.join", source, user)
	if err != nil {
		return nil, 503
	}
	if !allowed {
		return nil, 403
	}
	before, err := JoinSnapshot(ctx, db, source)
	if err != nil {
		return nil, 503
	}
	plan := &JoinPlan{Event: event, Before: before, Pending: joinHas(before, "pendingMemberUserIds", uid) || joinHas(before, "pendingRequestMemberUserIds", uid)}
	if uid == memberText(event, "creatorUserId") || !joinHas(before, "acceptedMemberUserIds", uid) && tournamentAdmissionLocked(event) {
		plan.InitialResult = JoinResult(event, before, source, slot, "unchanged", "", session, false)
		if uid != memberText(event, "creatorUserId") {
			plan.InitialResult["reason"] = "tournament-registration-closed"
		}
		return plan, 200
	}
	current, err := store.One[bson.M](db.Collection("activityMembers").FindOne(ctx, bson.M{"ownerType": "event", "ownerId": source, "userId": uid}))
	if err != nil {
		return nil, 503
	}
	var row bson.M
	if current != nil {
		row = *current
	}
	admins, _ := before["admins"].([]string)
	plan.Kind, err = pendingKind(ctx, db, event, row, admins, uid, requested)
	if err != nil {
		return nil, 503
	}
	plan.Slot, err = JoinEventRecord(ctx, db, slot, true)
	if err != nil {
		return nil, 503
	}
	if plan.Slot != nil {
		if plan.Slot["workspaceGroupId"] != user["workspaceGroupId"] || memberText(plan.Slot, "parentEventId") != source {
			return nil, 403
		}
		if recordFull(plan.Slot) {
			plan.Kind = "waitlist"
		}
	}
	return plan, 200
}

func (plan *JoinPlan) Apply(ctx context.Context, db *mongo.Database, user bson.M, outbox notify.NotificationDelivery, confirmed bool, session string) (*JoinOutcome, int) {
	result := &JoinOutcome{Result: plan.InitialResult}
	if result.Result != nil {
		return result, 200
	}
	source, slot := memberText(plan.Event, "sourceId"), memberText(plan.Slot, "sourceId")
	event := plan.Event
	var changed, accepted, sourceChanged bool
	for _, record := range []bson.M{plan.Event, plan.Slot} {
		if record == nil {
			continue
		}
		event = record
		decision := joinDecision{accept: confirmed && plan.Kind != "waitlist" && plan.Kind != "approval", kind: plan.Kind}
		applied, code := applyJoin(ctx, db, user, record, outbox, &decision)
		if code != 200 {
			return nil, code
		}
		changed, accepted = applied, decision.accepted
		result.Promoted = append(result.Promoted, decision.promoted...)
		id := memberText(record, "sourceId")
		if applied {
			result.Changed = append(result.Changed, id)
			if id == source {
				sourceChanged = true
			}
		}
		if decision.notice != nil {
			result.Notices = append(result.Notices, decision.notice)
		}
	}
	if slot != "" && refreshEventSlots(ctx, db, source) != nil {
		return nil, 503
	}
	after, err := JoinSnapshot(ctx, db, source)
	if err != nil {
		return nil, 503
	}
	snapshot := after
	if slot != "" {
		snapshot, err = JoinSnapshot(ctx, db, slot)
		if err != nil {
			return nil, 503
		}
	}
	state, reason := "pending", plan.Kind
	if accepted {
		state, reason = "accepted", ""
		result.Booking = event
	}
	result.Result = JoinResult(event, snapshot, source, slot, state, reason, session, changed)
	if slot != "" || slotParent(plan.Event) {
		parent, err := JoinEventRecord(ctx, db, source, false)
		if err != nil {
			return nil, 503
		}
		if parent != nil {
			result.Result["full"] = recordFull(parent)
		}
	}
	if sourceChanged {
		result.Result["counterDelta"] = joinCounterDelta(plan.Event, plan.Before, after, memberText(user, "userId"))
	}
	return result, 200
}
