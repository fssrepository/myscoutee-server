package service

import (
	"cmp"
	"context"
	"slices"
	"strings"
	"time"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-server/go/domain/events/dto"
)

func memberText(row bson.M, key string) string {
	s, _ := row[key].(string)
	return strings.TrimSpace(s)
}
func memberStatus(row bson.M) string {
	switch status := memberText(row, "status"); status {
	case "I", "pending", "deleted", "removed", "suppressed", "disqualified":
		return status
	}
	return "accepted"
}

func memberResource(ctx context.Context, db *mongo.Database, kind, id string) (bson.M, error) {
	switch kind {
	case "asset":
		var asset bson.M
		err := db.Collection("assets").FindOne(ctx, bson.M{"assetId": id}, options.FindOne().SetProjection(bson.M{"ownerUserId": 1, "capacityTotal": 1})).Decode(&asset)
		if err == mongo.ErrNoDocuments {
			return nil, nil
		}
		return asset, err
	case "event":
		return memberEvent(ctx, db, id, false)
	}
	return nil, nil
}

func memberPriority(m, resource bson.M, managers map[string]bool) int {
	if memberStatus(m) == "pending" {
		return 0
	}
	if roleOf(m, resource, managers) != "Member" {
		return 1
	}
	return 2
}

func MemberSummary(ctx context.Context, db *mongo.Database, user bson.M, owner dto.MemberOwner) (bson.M, int) {
	kind, id := strings.TrimSpace(owner.Kind), strings.TrimSpace(owner.ID)
	if id == "" || !slices.Contains([]string{"event", "subEvent", "group", "asset"}, kind) {
		return nil, 200
	}
	if kind == "event" {
		allowed, err := memberAccess(ctx, db, user, id, "", "", false)
		if err != nil {
			return nil, 503
		}
		if !allowed {
			return nil, 200
		}
	}
	result, err := memberSnapshot(ctx, db, kind, id, false)
	if err != nil {
		return nil, 503
	}
	return result, 200
}

func invitation(m bson.M) bool {
	k := memberText(m, "requestKind")
	return memberText(m, "pendingSource") == "admin" || k == "invite" || k == "waitlist-invite"
}

func orderedMemberIDs(rows []bson.M, resource bson.M, managers map[string]bool) ([]string, []string) {
	slices.SortStableFunc(rows, func(a, b bson.M) int {
		if n := cmp.Compare(memberPriority(a, resource, managers), memberPriority(b, resource, managers)); n != 0 {
			return n
		}
		if n := cmp.Compare(util.SortableDate(memberText(b, "actionAtIso")), util.SortableDate(memberText(a, "actionAtIso"))); n != 0 {
			return n
		}
		return strings.Compare(memberText(a, "userId"), memberText(b, "userId"))
	})
	accepted, pending := []string{}, []string{}
	for _, row := range rows {
		switch memberStatus(row) {
		case "accepted":
			if row["organizerOnly"] != true {
				accepted = append(accepted, memberText(row, "userId"))
			}
		case "pending":
			pending = append(pending, memberText(row, "userId"))
		}
	}
	return util.DistinctIDs(accepted), util.DistinctIDs(pending)
}

func memberSnapshot(ctx context.Context, db *mongo.Database, kind, id string, patch bool) (bson.M, error) {
	resource, err := memberResource(ctx, db, kind, id)
	if err != nil {
		return nil, err
	}
	rows, err := store.Find[bson.M](ctx, db.Collection("activityMembers"), bson.M{"ownerType": kind, "ownerId": id}, options.Find().SetProjection(bson.M{"ownerType": 1, "userId": 1, "status": 1, "role": 1, "actionAtIso": 1, "organizerOnly": 1, "pendingSource": 1, "requestKind": 1}))
	if err != nil {
		return nil, err
	}
	managers, err := eventManagers(ctx, db, kind, id, rows)
	if err != nil {
		return nil, err
	}
	return rosterSnapshot(kind, id, resource, rows, managers, patch), nil
}

func rosterSnapshot(kind, id string, resource bson.M, rows []bson.M, managers map[string]bool, patch bool) bson.M {
	accepted, pending := orderedMemberIDs(rows, resource, managers)
	capacity := max(len(accepted), accounts.Count(resource["capacityTotal"]))
	result := bson.M{"acceptedMembers": len(accepted), "pendingMembers": len(pending), "capacityTotal": capacity, "acceptedMemberUserIds": accepted, "pendingMemberUserIds": pending}
	if !patch {
		result["ownerType"], result["ownerId"] = kind, id
		return result
	}
	admins, invited, requests := []string{}, []string{}, []string{}
	for _, m := range rows {
		uid := memberText(m, "userId")
		switch memberStatus(m) {
		case "accepted":
			if roleOf(m, resource, managers) == "Admin" {
				admins = append(admins, uid)
			}
		case "I":
			invited = append(invited, uid)
		case "pending":
			if invitation(m) {
				invited = append(invited, uid)
			} else {
				requests = append(requests, uid)
			}
		}
	}
	result["admins"], result["invitedMemberUserIds"], result["pendingRequestMemberUserIds"] = util.DistinctIDs(admins), util.DistinctIDs(invited), util.DistinctIDs(requests)
	result["full"] = capacity > 0 && len(accepted) >= capacity
	return result
}

func SyncRoster(rows []bson.M, known []dto.KnownMember) bson.M {
	revisions := map[string]string{}
	for _, item := range known {
		revisions[item.ID] = item.Revision
	}
	current := map[string]bool{}
	upserts := []bson.M{}
	removed := []string{}
	for _, row := range rows {
		id, _ := row["id"].(string)
		current[id] = true
		v, ok := revisions[id]
		if !ok || row["revision"] != v {
			upserts = append(upserts, row)
		}
	}
	for _, item := range known {
		if !current[item.ID] {
			removed = append(removed, item.ID)
		}
	}
	return bson.M{"upserts": upserts, "removedIds": removed, "total": len(rows)}
}

// Older memberships may not have a role. Resolve asset managers once per event.
func eventManagers(ctx context.Context, db *mongo.Database, kind, id string, rows []bson.M) (map[string]bool, error) {
	if kind != "event" || !slices.ContainsFunc(rows, func(row bson.M) bool {
		return !slices.Contains([]string{"Admin", "Manager", "Member"}, memberText(row, "role"))
	}) {
		return nil, nil
	}
	return loadEventManagers(ctx, db, id)
}
func loadEventManagers(ctx context.Context, db *mongo.Database, id string) (map[string]bool, error) {
	groups, err := managersByEvent(ctx, db, []string{id})
	return groups[id], err
}
func managersByEvent(ctx context.Context, db *mongo.Database, ids []string) (map[string]map[string]bool, error) {
	groups := map[string]map[string]bool{}
	if len(ids) == 0 {
		return groups, nil
	}
	resources, err := store.Find[bson.M](ctx, db.Collection("activityResources"), bson.M{"ownerId": bson.M{"$in": ids}, "status": bson.M{"$ne": "D"}}, options.Find().SetProjection(bson.M{"ownerId": 1, "assetAssignmentIds": 1, "assetSettingsByType": 1, "supplyContributionEntriesByAssetId": 1, "assetOwnerUserId": 1}))
	if err != nil {
		return nil, err
	}

	for _, r := range resources {
		id := memberText(r, "ownerId")
		managers := groups[id]
		if managers == nil {
			managers = map[string]bool{}
			groups[id] = managers
		}
		managed := false
		assignments, _ := r["assetAssignmentIds"].(bson.M)
		for _, ids := range assignments {
			if len(accounts.ProfileStrings(ids)) > 0 {
				managed = true
			}
		}
		contributions, _ := r["supplyContributionEntriesByAssetId"].(bson.M)
		for key, v := range contributions {
			if items, _ := v.(bson.A); strings.TrimSpace(key) != "" && len(items) > 0 {
				managed = true
			}
		}
		settings, _ := r["assetSettingsByType"].(bson.M)
		for _, v := range settings {
			group, _ := v.(bson.M)
			for key, item := range group {
				if strings.TrimSpace(key) != "" {
					managed = true
				}
				entry, _ := item.(bson.M)
				if uid := memberText(entry, "addedByUserId"); uid != "" {
					managers[uid] = true
				}
			}
		}
		if uid := memberText(r, "assetOwnerUserId"); managed && uid != "" {
			managers[uid] = true
		}
	}
	return groups, nil
}
func roleOf(m, resource bson.M, managers map[string]bool) string {
	switch role := memberText(m, "role"); role {
	case "Admin", "Manager", "Member":
		return role
	}
	uid := memberText(m, "userId")
	switch m["ownerType"] {
	case "asset":
		if memberText(resource, "ownerUserId") == uid {
			return "Manager"
		}
	case "event":
		if memberText(resource, "creatorUserId") == uid || slices.Contains(accounts.ProfileStrings(resource["admins"]), uid) {
			return "Admin"
		}
		if managers[uid] {
			return "Manager"
		}
	}
	return "Member"
}

func refreshEventMembers(ctx context.Context, db *mongo.Database, id string, refreshSlots bool) error {
	patch, err := memberSnapshot(ctx, db, "event", id, true)
	if err != nil {
		return err
	}
	return saveEventMembers(ctx, db, id, refreshSlots, patch)
}

func saveEventMembers(ctx context.Context, db *mongo.Database, id string, refreshSlots bool, patch bson.M) error {
	_, err := db.Collection("events").UpdateMany(ctx, bson.M{"sourceId": id}, bson.M{"$set": patch})
	if err == nil && refreshSlots {
		return refreshEventSlots(ctx, db, id)
	}
	return err
}

func memberEvent(ctx context.Context, db *mongo.Database, id string, admission bool) (bson.M, error) {
	projection := bson.M{"status": 1, "eventType": 1, "updatedDate": 1, "creatorUserId": 1, "admins": 1, "capacityTotal": 1}
	if admission {
		for _, k := range []string{"sourceId", "workspaceGroupId", "parentEventId", "cancelledAtIso", "pricing", "location", "title", "avatar", "imageUrl", "blindMode", "startAtIso", "endAtIso", "subEvents"} {
			projection[k] = 1
		}
	}
	events, err := store.Find[bson.M](ctx, db.Collection("events"), bson.M{"sourceId": id}, options.Find().SetProjection(projection))
	if err != nil {
		return nil, err
	}
	return preferredMemberEvent(events), nil
}

func preferredMemberEvent(events []bson.M) bson.M {
	var preferred bson.M
	for _, row := range events {
		active, current := row["status"] == "A", preferred["status"] == "A"
		if preferred == nil || active && !current || active == current && util.SortableDate(memberText(row, "updatedDate")) >= util.SortableDate(memberText(preferred, "updatedDate")) {
			preferred = row
		}
	}
	return preferred
}

// EnsureCreatorAdmin repairs only the creator's membership, retaining existing history.
func (a *EventAction) EnsureCreatorAdmin(ctx context.Context, db *mongo.Database, effects ReopeningEffects, finish FinalizeReservation, w EventLifecycleWork) (bool, int) {
	uid := memberText(a.Event, "creatorUserId")
	if uid == "" {
		return false, 200
	}
	lock := eventJoinLock(a.ID)
	lock.Lock()
	defer lock.Unlock()
	members := db.Collection("activityMembers")
	filter := bson.M{"ownerType": "event", "ownerId": a.ID, "userId": uid}
	var current bson.M
	err := members.FindOne(ctx, filter).Decode(&current)
	if err != nil && err != mongo.ErrNoDocuments {
		return false, 503
	}
	if memberStatus(current) == "accepted" && memberText(current, "role") == "Admin" && memberText(current, "pendingSource") == "" && memberText(current, "requestKind") == "" && memberText(current, "invitedByUserId") == "" {
		return false, 200
	}
	now := util.ISO(time.Now())
	start := cmp.Or(memberText(a.Event, "startAtIso"), now)
	actor := cmp.Or(a.Actor, uid)
	created := bson.M{"syncKey": util.UUID(), "actionAtIso": start, "metAtIso": start, "metWhere": memberText(a.Event, "location"), "createdDate": now, "createdUser": uid}
	fields := bson.M{"status": "accepted", "role": "Admin", "pendingSource": nil, "requestKind": nil, "invitedByUserId": nil, "managerGrantedByUserId": nil, "updatedDate": now, "updatedUser": actor}
	_, err = members.UpdateOne(ctx, filter, bson.M{"$set": fields, "$setOnInsert": created}, options.UpdateOne().SetUpsert(true))
	if mongo.IsDuplicateKeyError(err) {
		return false, 409
	}
	if err != nil || effects.MembersChanged(ctx, db, a.ID, actor) != nil || finish(ctx, db, uid, a.ID, false) != nil || reconcileParticipation(ctx, db, a.ID, nil) != nil || refreshEventMembers(ctx, db, a.ID, true) != nil || w.Refresh(ctx, db, a.ID) != nil {
		return false, 503
	}
	return true, 200
}

// syncAcceptedOwnerMembers replaces the visible roster and keeps suppression and audit history.
func syncAcceptedOwnerMembers(ctx context.Context, db *mongo.Database, kind, id, actor string, ids []string, current []bson.M, now string) int {
	existing := map[string]bson.M{}
	for _, row := range current {
		existing[memberText(row, "userId")] = row
	}
	retained := map[string]bool{}
	for _, uid := range ids {
		if memberStatus(existing[uid]) == "suppressed" {
			return 409
		}
		retained[uid] = true
	}
	var managers map[string]bool
	if kind == "event" {
		var err error
		managers, err = loadEventManagers(ctx, db, id)
		if err != nil {
			return 503
		}
	}
	var writes memberWrites
	for _, uid := range util.DistinctIDs(ids) {
		row := existing[uid]
		role := memberText(row, "role")
		if role != "Admin" && role != "Manager" {
			role = "Member"
			if managers[uid] {
				role = "Manager"
			}
		}
		patch := bson.M{"ownerType": kind, "ownerId": id, "userId": uid, "role": role, "status": "accepted", "pendingSource": nil, "requestKind": nil, "invitedByUserId": nil, "actionAtIso": now, "metAtIso": cmp.Or(memberText(row, "metAtIso"), now), "metWhere": memberText(row, "metWhere"), "createdDate": cmp.Or(memberText(row, "createdDate"), now), "createdUser": memberText(row, "createdUser"), "updatedUser": cmp.Or(actor, memberText(row, "updatedUser"), uid), "updatedDate": now}
		if memberText(row, "syncKey") == "" {
			patch["syncKey"] = util.UUID()
		}
		if row == nil {
			patch["createdUser"] = cmp.Or(actor, uid)
		}
		writes.add(row, patch)
	}
	for _, row := range current {
		uid := memberText(row, "userId")
		if uid == "" || retained[uid] || slices.Contains([]string{"removed", "deleted", "suppressed"}, memberStatus(row)) {
			continue
		}
		writes.add(row, DeletedMemberFields(actor, now))
	}
	return writes.save(ctx, db)
}

type memberWrites struct {
	models  []mongo.WriteModel
	updated int64
}

func (w *memberWrites) add(row, patch bson.M) {
	if row == nil {
		w.models = append(w.models, mongo.NewInsertOneModel().SetDocument(patch))
		return
	}
	w.updated++
	w.models = append(w.models, mongo.NewUpdateOneModel().SetFilter(bson.M{"_id": row["_id"], "status": row["status"], "updatedDate": row["updatedDate"]}).SetUpdate(bson.M{"$set": patch}))
}

func (w *memberWrites) save(ctx context.Context, db *mongo.Database) int {
	if len(w.models) == 0 {
		return 200
	}
	result, err := db.Collection("activityMembers").BulkWrite(ctx, w.models)
	if err != nil {
		if mongo.IsDuplicateKeyError(err) {
			return 409
		}
		return 503
	}
	if result.MatchedCount != w.updated {
		return 409
	}
	return 200
}

func NotificationAudience(ctx context.Context, db *mongo.Database, eventID, scope string) ([]string, error) {
	snapshot, err := memberSnapshot(ctx, db, "event", eventID, scope == "all")
	if err != nil {
		return nil, err
	}
	var ids []string
	add := func(key string) { values, _ := snapshot[key].([]string); ids = append(ids, values...) }
	if scope != "pending" {
		add("acceptedMemberUserIds")
	}
	if scope != "accepted" {
		add("pendingMemberUserIds")
	}
	if scope == "all" {
		add("invitedMemberUserIds")
		add("pendingRequestMemberUserIds")
	}
	return util.DistinctIDs(ids), nil
}
