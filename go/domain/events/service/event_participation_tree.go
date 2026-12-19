package service

import (
	"cmp"
	"context"
	"errors"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	notify "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/api"
	notifications "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"maps"
	"regexp"
	"slices"
	"strings"
	"time"
)

func participationTree(ctx context.Context, db *mongo.Database, id, uid string) ([]bson.M, error) {
	return participantTrees(ctx, db, id, []string{uid})
}
func participantTrees(ctx context.Context, db *mongo.Database, id string, users []string) ([]bson.M, error) {
	return store.Find[bson.M](ctx, db.Collection("activityMembers"), bson.M{"userId": bson.M{"$in": users}, "$or": bson.A{
		bson.M{"ownerType": "event", "ownerId": id},
		bson.M{"ownerType": bson.M{"$in": []string{"event", "subEvent", "group"}}, "ownerId": bson.M{"$regex": "^" + regexp.QuoteMeta(id) + ":"}},
	}})
}

func participationEvents(ctx context.Context, db *mongo.Database, ids []string) (map[string][]bson.M, error) {
	rows, err := store.Find[bson.M](ctx, db.Collection("events"), bson.M{"sourceId": bson.M{"$in": ids}})
	if err != nil {
		return nil, err
	}
	result := map[string][]bson.M{}
	for _, doc := range rows {
		id := field(doc, "sourceId")
		result[id] = append(result[id], doc)
	}
	return result, nil
}

func leaveSuccessor(ctx context.Context, db *mongo.Database, event, current bson.M, uid string) (string, bool, error) {
	creator := field(event, "creatorUserId")
	if memberStatus(current) != "accepted" || creator != uid && roleOf(current, event, nil) != "Admin" {
		return "", true, nil
	}
	members, err := store.Find[bson.M](ctx, db.Collection("activityMembers"), bson.M{"ownerType": "event", "ownerId": event["sourceId"], "userId": bson.M{"$ne": uid}})
	if err != nil {
		return "", false, err
	}
	successor := ""
	var first int64
	for _, candidate := range members {
		if memberStatus(candidate) != "accepted" || roleOf(candidate, event, nil) != "Admin" {
			continue
		}
		user, at := field(candidate, "userId"), util.SortableDate(field(candidate, "actionAtIso"))
		if user != "" && (successor == "" || at < first || at == first && user < successor) {
			first, successor = at, user
		}
	}
	if creator != uid {
		return "", creator != "" || successor != "", nil
	}
	return successor, successor != "", nil
}

func transferEventOwnership(ctx context.Context, db *mongo.Database, id, uid, successor, now string) error {
	events := db.Collection("events")
	docs, err := store.Find[bson.M](ctx, events, bson.M{"sourceId": id})
	if err != nil || len(docs) == 0 {
		return err
	}
	canonical := preferredMemberEvent(docs)
	for _, row := range docs {
		if field(row, "ownerUserId") == uid && field(row, "creatorUserId") == uid {
			canonical = row
			break
		}
	}
	var profile bson.M
	err = db.Collection("users").FindOne(ctx, bson.M{"userId": successor}, options.FindOne().SetProjection(bson.M{"name": 1, "initials": 1, "gender": 1, "city": 1})).Decode(&profile)
	if err != nil && err != mongo.ErrNoDocuments {
		return err
	}
	gender := ""
	if profile != nil {
		gender = "man"
		if field(profile, "gender") == "woman" {
			gender = "woman"
		}
	}
	common := bson.M{"creatorUserId": successor, "creatorName": cmp.Or(field(profile, "name"), successor), "creatorInitials": field(profile, "initials"), "creatorGender": gender, "creatorCity": field(profile, "city"), "updatedUser": uid, "updatedDate": now}
	writes := []mongo.WriteModel{}
	for _, doc := range docs {
		if memberID(doc) != memberID(canonical) && field(doc, "ownerUserId") == successor {
			writes = append(writes, mongo.NewDeleteOneModel().SetFilter(bson.M{"_id": doc["_id"], "sourceId": id, "ownerUserId": successor}))
		}
	}
	for _, doc := range docs {
		patch := maps.Clone(common)
		if memberID(doc) == memberID(canonical) {
			patch["ownerUserId"] = successor
		} else if field(doc, "ownerUserId") == successor {
			continue
		}
		admins := util.DistinctIDs(append(accounts.ProfileStrings(doc["admins"]), successor))
		patch["admins"] = slices.DeleteFunc(admins, func(v string) bool { return v == uid })
		writes = append(writes, mongo.NewUpdateOneModel().SetFilter(bson.M{"_id": doc["_id"], "sourceId": id, "creatorUserId": doc["creatorUserId"]}).SetUpdate(bson.M{"$set": patch}))
	}
	if _, err := events.BulkWrite(ctx, writes); err != nil {
		return err
	}
	return refreshEventSlots(ctx, db, id)
}

func ownerEvent(docs []bson.M, uid string) bson.M {
	var own []bson.M
	for _, row := range docs {
		if field(row, "ownerUserId") == uid {
			own = append(own, row)
		}
	}
	return preferredMemberEvent(own)
}

// Save the user's trash copy before suppressing membership so a retry can repair missing copies.
func trashParticipation(ctx context.Context, db *mongo.Database, ids []string, root, uid, now string, repair bool) (bool, error) {
	docs, err := participationEvents(ctx, db, ids)
	if err != nil {
		return false, err
	}
	if repair {
		for _, row := range docs[root] {
			if field(row, "ownerUserId") == uid && field(row, "status") == "T" && field(row, "statusBeforeSuppression") != "" {
				return false, nil
			}
		}
	}
	writes := []mongo.WriteModel{}
	for _, id := range ids {
		own := ownerEvent(docs[id], uid)
		base := own
		if base == nil {
			base = preferredMemberEvent(docs[id])
		}
		if base == nil {
			continue
		}
		patch := bson.M{"status": "T", "trashedAtIso": now, "updatedDate": now, "updatedUser": uid}
		if field(base, "status") != "T" {
			patch["statusBeforeSuppression"] = base["status"]
		}
		if own == nil {
			next := maps.Clone(base)
			next["_id"], next["syncKey"], next["ownerUserId"] = bson.NewObjectID(), util.UUID(), uid
			maps.Copy(next, patch)
			writes = append(writes, mongo.NewInsertOneModel().SetDocument(next))
		} else {
			writes = append(writes, mongo.NewUpdateOneModel().SetFilter(bson.M{"_id": own["_id"], "sourceId": id, "ownerUserId": uid}).SetUpdate(bson.M{"$set": patch}))
		}
	}
	if len(writes) == 0 {
		return false, nil
	}
	_, err = db.Collection("events").BulkWrite(ctx, writes)
	return err == nil, err
}

func groupCounterScope(id string) (string, string) {
	if i := strings.Index(id, ":mingle-round-"); i > 0 {
		if sub, _, ok := strings.Cut(id[i+1:], ":table:"); ok {
			return id[:i], sub
		}
	}
	if parent, _, ok := strings.Cut(id, ":group:"); ok {
		if i := strings.LastIndexByte(parent, ':'); i > 0 {
			return parent[:i], parent[i+1:]
		}
	}
	return "", ""
}

func refreshSubEventMembers(ctx context.Context, db *mongo.Database, id string) error {
	i := strings.LastIndexByte(id, ':')
	if i <= 0 || i == len(id)-1 {
		return nil
	}
	parent, sub := AuthorizationEventID(id[:i], ""), id[i+1:]
	snapshot, err := memberSnapshot(ctx, db, "subEvent", id, false)
	if err != nil {
		return err
	}
	result, err := db.Collection("events").UpdateMany(ctx, bson.M{"sourceId": parent, "subEvents.id": sub}, bson.M{"$set": bson.M{"subEvents.$[stage].membersAccepted": snapshot["acceptedMembers"], "subEvents.$[stage].membersPending": snapshot["pendingMembers"]}}, options.UpdateMany().SetArrayFilters([]any{bson.M{"stage.id": sub}}))
	if err != nil || result.MatchedCount == 0 {
		return err
	}
	return refreshEventSlots(ctx, db, parent)
}

func refreshParticipationTree(ctx context.Context, db *mongo.Database, ids []string, uid string, tree []bson.M) error {
	for _, id := range ids {
		if err := SyncParticipation(ctx, db, id, uid); err != nil {
			return err
		}
		if err := refreshEventMembers(ctx, db, id, false); err != nil {
			return err
		}
	}
	subEvents := []string{}
	groups := [][2]string{}
	for _, member := range tree {
		owner := field(member, "ownerId")
		switch field(member, "ownerType") {
		case "subEvent":
			subEvents = append(subEvents, owner)
		case "group":
			root, sub := groupCounterScope(owner)
			pair := [2]string{root, sub}
			if root != "" && sub != "" && !slices.Contains(groups, pair) {
				groups = append(groups, pair)
			}
		}
	}
	for _, sub := range util.DistinctIDs(subEvents) {
		if err := refreshSubEventMembers(ctx, db, sub); err != nil {
			return err
		}
	}
	for _, pair := range groups {
		if err := syncTournamentParent(ctx, db, pair[0], pair[1]); err != nil {
			return err
		}
	}
	return nil
}

func restorable(status string) bool {
	return slices.Contains([]string{"accepted", "pending", "I", "disqualified"}, status)
}

func writeParticipationStates(ctx context.Context, db *mongo.Database, root, uid, now string, tree []bson.M, restore bool) error {
	writes := []mongo.WriteModel{}
	for _, member := range tree {
		filter := bson.M{"_id": member["_id"], "userId": uid, "status": member["status"]}
		patch := bson.M{"statusBeforeSuppression": memberStatus(member), "status": "suppressed", "suppressionRootOwnerId": root, "suppressedAtIso": now, "updatedDate": now, "updatedUser": uid}
		if restore {
			filter["suppressionRootOwnerId"] = member["suppressionRootOwnerId"]
			patch = bson.M{"status": restoreMemberStatus(member), "statusBeforeSuppression": nil, "suppressionRootOwnerId": nil, "suppressedAtIso": nil, "updatedDate": now, "updatedUser": uid}
		}
		writes = append(writes, mongo.NewUpdateOneModel().SetFilter(filter).SetUpdate(bson.M{"$set": patch}))
	}
	result, err := db.Collection("activityMembers").BulkWrite(ctx, writes)
	if err != nil {
		return err
	}
	if result.MatchedCount != int64(len(writes)) {
		return errors.New("event membership changed during participation update")
	}
	return nil
}

func SuppressEventParticipation(ctx context.Context, db *mongo.Database, user bson.M, id string, outbox notify.NotificationDelivery, cleanup func(string) (map[string]string, error)) (*EventRemoval, int) {
	uid := field(user, "userId")
	if id == "" || uid == "" {
		return nil, 400
	}
	lock := eventJoinLock(id)
	lock.Lock()
	defer lock.Unlock()
	event, err := memberEvent(ctx, db, id, true)
	if err != nil {
		return nil, 503
	}
	if event == nil || field(event, "workspaceGroupId") != field(user, "workspaceGroupId") {
		return nil, 403
	}
	tree, err := participationTree(ctx, db, id, uid)
	if err != nil {
		return nil, 503
	}
	var current bson.M
	for _, row := range tree {
		if field(row, "ownerType") == "event" && field(row, "ownerId") == id {
			current = row
			break
		}
	}
	if current == nil {
		return nil, 200
	}
	state := memberStatus(current)
	repair := state == "suppressed" && field(current, "suppressionRootOwnerId") == id && restorable(field(current, "statusBeforeSuppression"))
	if !repair && !slices.Contains([]string{"accepted", "pending", "I"}, state) {
		return nil, 200
	}
	now := util.ISO(time.Now())
	result := &EventRemoval{EventMemberStatus: EventMemberStatus{Event: event, At: now, Action: "left"}, Repair: repair}
	if repair {
		state = field(current, "statusBeforeSuppression")
	} else {
		successor, allowed, err := leaveSuccessor(ctx, db, event, current, uid)
		if err != nil {
			return nil, 503
		}
		if !allowed {
			return nil, 200
		}
		if successor != "" {
			if transferEventOwnership(ctx, db, id, uid, successor, now) != nil {
				return nil, 503
			}
			result.Successor = successor
			result.Event, err = memberEvent(ctx, db, id, true)
			if err != nil {
				return nil, 503
			}
		}
	}
	tree = slices.DeleteFunc(tree, func(row bson.M) bool {
		if repair {
			return memberStatus(row) != "suppressed" || field(row, "suppressionRootOwnerId") != id
		}
		return !restorable(memberStatus(row))
	})
	for _, row := range tree {
		if field(row, "ownerType") == "event" {
			result.Sources = append(result.Sources, field(row, "ownerId"))
		}
	}
	result.Sources = util.DistinctIDs(result.Sources)
	saved, err := trashParticipation(ctx, db, result.Sources, id, uid, now, repair)
	if err != nil {
		return nil, 503
	}
	result.Applied = !repair || saved
	if !repair && writeParticipationStates(ctx, db, id, uid, now, tree, false) != nil {
		return nil, 503
	}
	result.Pending = state != "accepted"
	result.Announce = !repair && !result.Pending
	if repair && refreshParticipationTree(ctx, db, result.Sources, uid, tree) != nil {
		return nil, 503
	}
	if !result.Pending {
		result.Assets, err = cleanup(now)
		if err != nil {
			return nil, 503
		}
		waiting, err := refreshWithWaitlist(ctx, db, result.Event, true, outbox)
		if err != nil {
			return nil, 503
		}
		result.Promoted = waiting.promoted
		if result.Announce {
			result.Name, err = memberDisplayName(ctx, db, uid)
			if err != nil || removalAudience(ctx, db, id, result) != nil || NotifyEventMemberStatus(ctx, outbox, &result.EventMemberStatus, uid, uid) != nil {
				return nil, 503
			}
		}
	}
	if !repair {
		if refreshParticipationTree(ctx, db, result.Sources, uid, tree) != nil {
			return nil, 503
		}
		if result.Pending && invitation(current) {
			inbox := notifications.Inbox{DB: db, Recipient: cmp.Or(field(user, "accountUserId"), uid)}
			if inbox.MarkEventInvitationResolved(ctx, id) != nil {
				return nil, 503
			}
		} else if state == "pending" && field(current, "requestKind") != "payment" {
			admins := append([]string{field(event, "creatorUserId")}, accounts.ProfileStrings(event["admins"])...)
			if notifyJoinRequestChanged(ctx, outbox, event, user, admins, now, true) != nil {
				return nil, 503
			}
		}
	}
	return result, 200
}

func canonicalParticipationEvent(docs []bson.M) bson.M {
	var originals []bson.M
	for _, doc := range docs {
		if owner := field(doc, "ownerUserId"); owner != "" && owner == field(doc, "creatorUserId") {
			originals = append(originals, doc)
		}
	}
	return preferredMemberEvent(originals)
}
func restoreMemberStatus(row bson.M) string {
	if memberStatus(row) == "deleted" {
		return "accepted"
	}
	return field(row, "statusBeforeSuppression")
}
func restorableMember(row bson.M, id string) bool {
	return memberStatus(row) == "suppressed" && field(row, "suppressionRootOwnerId") == id && restorable(field(row, "statusBeforeSuppression"))
}
func restoreEventStatus(s string) string {
	switch s {
	case "", "T", "UR", "B", "D", "I":
		return "A"
	}
	return s
}

// Validate every accepted event and slot before changing the first membership.
func (a *EventAction) RestoreParticipation(ctx context.Context, db *mongo.Database) (bool, *EventApproval, int) {
	id, uid := a.ID, a.Actor
	lock := eventJoinLock(id)
	lock.Lock()
	defer lock.Unlock()
	tree, err := participationTree(ctx, db, id, uid)
	if err != nil {
		return false, nil, 503
	}
	var root bson.M
	ids := []string{id}
	for _, row := range tree {
		if field(row, "ownerType") != "event" {
			continue
		}
		if owner := field(row, "ownerId"); owner == id {
			root = row
		} else if field(row, "suppressionRootOwnerId") == id {
			ids = append(ids, owner)
		}
	}
	if root == nil {
		return false, nil, 200
	}
	docs, err := participationEvents(ctx, db, util.DistinctIDs(ids))
	if err != nil {
		return false, nil, 503
	}
	canonical := canonicalParticipationEvent(docs[id])
	if canonical == nil || canonical["status"] == "T" || canonical["workspaceGroupId"] != a.Event["workspaceGroupId"] {
		return false, nil, 200
	}
	overlay := slices.ContainsFunc(docs[id], func(d bson.M) bool { return field(d, "ownerUserId") == uid && d["status"] == "T" })
	// Older records lack a suppression marker. An organizer deletion is never a self-leave.
	legacy := overlay && memberStatus(root) == "deleted" && field(root, "suppressionRootOwnerId") == "" && field(root, "updatedUser") == uid
	invite := overlay && (memberStatus(root) == "I" || memberStatus(root) == "pending" && invitation(root))
	if !legacy && !invite && !restorableMember(root, id) {
		return false, nil, 200
	}
	var restored, rootMembers []bson.M
	affected := []string{}
	for _, row := range tree {
		owner := field(row, "ownerId")
		isRoot := field(row, "ownerType") == "event" && owner == id
		if !restorableMember(row, id) && !(isRoot && legacy) {
			continue
		}
		restored = append(restored, row)
		if field(row, "ownerType") != "event" || len(docs[owner]) == 0 {
			continue
		}
		affected = append(affected, owner)
		if restoreMemberStatus(row) != "accepted" {
			continue
		}
		event := canonicalParticipationEvent(docs[owner])
		if event == nil || event["status"] == "T" || event["workspaceGroupId"] != a.Event["workspaceGroupId"] {
			return false, nil, 200
		}
		rows, err := store.Find[bson.M](ctx, db.Collection("activityMembers"), bson.M{"ownerType": "event", "ownerId": owner}, options.Find().SetProjection(bson.M{"userId": 1, "status": 1, "role": 1, "organizerOnly": 1, "pendingSource": 1, "requestKind": 1}))
		if err != nil {
			return false, nil, 503
		}
		if joinAtCapacity(event, rows, uid) {
			return false, nil, 200
		}
		if isRoot {
			rootMembers = rows
		}
	}
	now := util.ISO(time.Now())
	var writes []mongo.WriteModel
	for owner, list := range docs {
		event := canonicalParticipationEvent(list)
		if event == nil || event["status"] == "T" {
			continue
		}
		for _, doc := range list {
			before := field(doc, "statusBeforeSuppression")
			if field(doc, "ownerUserId") != uid || doc["status"] != "T" || (!invite && before == "") {
				continue
			}
			filter := bson.M{"_id": doc["_id"], "ownerUserId": uid, "status": "T"}
			fields := bson.M{"status": restoreEventStatus(before), "statusBeforeSuppression": nil, "trashedAtIso": nil, "updatedDate": now, "updatedUser": uid}
			writes = append(writes, mongo.NewUpdateOneModel().SetFilter(filter).SetUpdate(bson.M{"$set": fields}))
			affected = append(affected, owner)
		}
	}
	if len(writes)+len(restored) == 0 {
		return false, nil, 200
	}
	if len(writes) > 0 {
		result, err := db.Collection("events").BulkWrite(ctx, writes)
		if err != nil || result.MatchedCount != int64(len(writes)) {
			return false, nil, 503
		}
	}
	if len(restored) > 0 && writeParticipationStates(ctx, db, id, uid, now, restored, true) != nil {
		return false, nil, 503
	}
	if err = refreshParticipationTree(ctx, db, util.DistinctIDs(affected), uid, restored); err != nil {
		return false, nil, 503
	}
	if rootMembers == nil {
		return true, nil, 200
	}
	for _, member := range rootMembers {
		if field(member, "userId") == uid {
			member["status"] = "accepted"
		}
	}
	approval, code := joinedAudience(ctx, db, &EventApproval{Event: canonical, At: now}, rootMembers, uid, false)
	return true, approval, code
}

type ReopeningEffects struct {
	Cleanup        func([]string, string) error
	Reservations   func(context.Context, *mongo.Database, string, []string) error
	Counters       func(context.Context, *mongo.Database, []string) error
	MembersChanged func(context.Context, *mongo.Database, string, string) error
}

// Only a cancelled draft with all refunds complete can discard its old participation.
func (a *EventAction) RetireCancelledParticipation(ctx context.Context, db *mongo.Database, effects ReopeningEffects) error {
	id := a.ID
	lock := eventJoinLock(id)
	lock.Lock()
	defer lock.Unlock()
	members := db.Collection("activityMembers")
	roots, err := store.Find[bson.M](ctx, members, bson.M{"ownerType": "event", "ownerId": id, "role": bson.M{"$ne": "Admin"}}, options.Find().SetProjection(bson.M{"userId": 1}))
	if err != nil {
		return err
	}
	var users []string
	for _, row := range roots {
		users = append(users, field(row, "userId"))
	}
	users = util.DistinctIDs(users)
	if len(users) == 0 {
		return nil
	}
	tree, err := participantTrees(ctx, db, id, users)
	if err != nil {
		return err
	}
	ids := []string{id}
	var keys bson.A
	for _, row := range tree {
		keys = append(keys, row["_id"])
		if field(row, "ownerType") == "event" {
			ids = append(ids, field(row, "ownerId"))
		}
	}
	ids = util.DistinctIDs(ids)
	now := util.ISO(time.Now())
	fields := DeletedMemberFields(a.Actor, now)
	fields["status"] = "removed"
	if _, err = members.UpdateMany(ctx, bson.M{"_id": bson.M{"$in": keys}, "userId": bson.M{"$in": users}}, bson.M{"$set": fields}); err != nil {
		return err
	}
	// Keep the roots addressable so a retry can finish an interrupted cleanup.
	if err = effects.Cleanup(users, now); err != nil {
		return err
	}
	if err = refreshParticipationTree(ctx, db, ids, "", tree); err != nil {
		return err
	}
	for _, source := range ids {
		if err = effects.Reservations(ctx, db, source, users); err != nil {
			return err
		}
		if err = reconcileParticipation(ctx, db, source, nil); err != nil {
			return err
		}
	}
	if err = effects.Counters(ctx, db, users); err != nil {
		return err
	}
	return effects.MembersChanged(ctx, db, id, a.Actor)
}
