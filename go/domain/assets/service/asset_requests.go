package service

import (
	"cmp"
	"context"
	"errors"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	notify "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/api"
	affinity "github.com/fssrepository/myscoutee-server/go/domain/affinity/service"
	events "github.com/fssrepository/myscoutee-server/go/domain/events/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"maps"
	"slices"
	"strings"
	"time"
)

func assetRequests(asset bson.M) []bson.M {
	requests, _ := asset["requests"].(bson.A)
	rows := make([]bson.M, 0, len(requests))
	for _, v := range requests {
		if r, ok := v.(bson.M); ok {
			rows = append(rows, r)
		}
	}
	return rows
}

func requestID(row bson.M) string {
	if id, ok := row["_id"].(bson.ObjectID); ok {
		return id.Hex()
	}
	return cmp.Or(text(row, "_id"), text(row, "id"))
}

// Keep the per-request documents used by membership and booking queries in sync.
func projectAssetRequests(ctx context.Context, db *mongo.Database, before, asset bson.M) error {
	id, owner := text(asset, "assetId"), text(asset, "ownerUserId")
	if id == "" || owner == "" {
		return nil
	}
	collection := db.Collection("assetRequests")
	if old := text(before, "ownerUserId"); old != "" && old != owner {
		if _, err := collection.DeleteMany(ctx, bson.M{"ownerUserId": old, "assetId": id}); err != nil {
			return err
		}
	}
	scope := bson.M{"ownerUserId": owner, "assetId": id}
	current, err := store.Find[bson.M](ctx, collection, scope, options.Find().SetProjection(bson.M{"createdDate": 1, "menuActions": 1}))
	if err != nil {
		return err
	}
	byID := map[string]bson.M{}
	for _, prior := range current {
		byID[text(prior, "_id")] = prior
	}
	prefix := id + ":request:"
	stale := map[string]bool{}
	for _, row := range assetRequests(before) {
		if key := requestID(row); key != "" {
			stale[prefix+key] = true
		}
	}
	now := util.ISO(time.Now())
	updated := cmp.Or(text(asset, "updatedDate"), now)
	writes := []mongo.WriteModel{}
	for _, request := range assetRequests(asset) {
		key := requestID(request)
		if key == "" {
			continue
		}
		pid := prefix + key
		delete(stale, pid)
		prior := byID[pid]
		menus := accounts.ProfileStrings(prior["menuActions"])
		if text(request, "note") == "Promoted to asset manager." {
			menus = []string{"revokeManager"}
		} else if slices.Contains(menus, "revokeManager") {
			menus = []string{"makeManager"}
		}
		created := cmp.Or(text(prior, "createdDate"), text(request, "requestedAtIso"), text(asset, "createdDate"), now)
		row := bson.M{"_id": pid, "requestId": key, "assetId": id, "ownerUserId": owner, "ownerKey": "asset:" + id, "assetCapacity": accounts.Count(asset["capacityTotal"]), "booking": request["booking"], "menuActions": menus, "createdDate": created, "updatedDate": updated}
		for _, k := range []string{"userId", "name", "initials", "gender", "status", "note", "requestKind", "requestedAtIso"} {
			row[k] = text(request, k)
		}
		writes = append(writes, mongo.NewReplaceOneModel().SetFilter(bson.M{"_id": pid}).SetReplacement(row).SetUpsert(true))
	}
	if len(stale) > 0 {
		ids := make([]string, 0, len(stale))
		for key := range stale {
			ids = append(ids, key)
		}
		scope["_id"] = bson.M{"$in": ids}
		writes = append(writes, mongo.NewDeleteManyModel().SetFilter(scope))
	}
	if len(writes) == 0 {
		return nil
	}
	_, err = collection.BulkWrite(ctx, writes)
	return err
}

func removedAssetMember(member bson.M) bool {
	status := text(member, "status")
	return status == "removed" || status == "deleted"
}

func deletedRequest(req bson.M) bool {
	status := text(req, "status")
	return strings.EqualFold(status, "D") || strings.EqualFold(status, "deleted")
}

func bookingScope(req bson.M) (string, string) {
	booking, _ := req["booking"].(bson.M)
	return text(booking, "eventId"), text(booking, "subEventId")
}

func syncAssetRequestProjection(ctx context.Context, db *mongo.Database, before, asset bson.M) error {
	if err := projectAssetRequests(ctx, db, before, asset); err != nil {
		return err
	}
	id, actor := text(asset, "assetId"), text(asset, "updatedUser")
	byID := map[string]bool{}
	remaining := map[[3]string]bool{}
	scopes := [][2]string{}
	seen := map[[2]string]bool{}
	for _, doc := range []bson.M{before, asset} {
		for _, req := range assetRequests(doc) {
			owner, sub := bookingScope(req)
			key := [2]string{owner, sub}
			if owner != "" && sub != "" && !seen[key] {
				seen[key] = true
				scopes = append(scopes, key)
			}
		}
	}
	for _, req := range assetRequests(asset) {
		if deletedRequest(req) {
			continue
		}
		byID[requestID(req)] = true
		owner, sub := bookingScope(req)
		remaining[[3]string{owner, sub, text(req, "userId")}] = true
	}
	for _, req := range assetRequests(before) {
		if text(req, "requestKind") != "borrow" || text(req, "status") != "pending" || byID[requestID(req)] {
			continue
		}
		owner, sub := bookingScope(req)
		borrower := text(req, "userId")
		key := [3]string{owner, sub, borrower}
		if owner == "" || sub == "" || borrower == "" || remaining[key] {
			continue
		}
		if err := events.RemoveCancelledBorrowAssignment(ctx, db, owner, sub, id, borrower, actor); err != nil {
			return err
		}
		remaining[key] = true
	}
	for _, scope := range scopes {
		if err := events.RefreshResourceMetricsForScope(ctx, db, scope[0], scope[1], actor); err != nil {
			return err
		}
	}
	return nil
}

func saveAssetRequests(ctx context.Context, db *mongo.Database, current, patch bson.M) error {
	filter := bson.M{"_id": current["_id"], "updatedDate": current["updatedDate"], "assetId": current["assetId"]}
	result, err := db.Collection("assets").UpdateOne(ctx, filter, bson.M{"$set": patch})
	if err != nil {
		return err
	}
	if result.MatchedCount == 0 {
		return errors.New("asset requests changed concurrently")
	}
	next := maps.Clone(current)
	maps.Copy(next, patch)
	if err := syncAssetRequestProjection(ctx, db, current, next); err != nil {
		return err
	}
	return affinity.AssetRequestsChanged(ctx, db, text(next, "assetId"), text(next, "updatedUser"))
}

type RefreshOwner func(context.Context, *mongo.Database, string) error

func deleteAssetRequests(ctx context.Context, db *mongo.Database, ids []string, actor, fallback, now string, refresh RefreshOwner, matches func(bson.M) bool) ([]string, error) {
	changed := []string{}
	ids = util.DistinctIDs(ids)
	if len(ids) == 0 {
		return changed, nil
	}
	if now == "" {
		now = util.ISO(time.Now())
	}
	assets, err := store.Find[bson.M](ctx, db.Collection("assets"), bson.M{"assetId": bson.M{"$in": ids}})
	if err != nil {
		return nil, err
	}
	for _, asset := range assets {
		updated := false
		requests := bson.A{}
		for _, req := range assetRequests(asset) {
			if !deletedRequest(req) && matches(req) {
				req = maps.Clone(req)
				req["status"] = "D"
				updated = true
			}
			requests = append(requests, req)
		}
		if !updated {
			continue
		}
		owner := text(asset, "ownerUserId")
		patch := bson.M{"requests": requests, "updatedDate": now, "updatedUser": cmp.Or(actor, fallback, owner)}
		if err := saveAssetRequests(ctx, db, asset, patch); err != nil {
			return nil, err
		}
		if err := refresh(ctx, db, owner); err != nil {
			return nil, err
		}
		changed = append(changed, text(asset, "assetId"))
	}
	return changed, nil
}

func DeleteEventAssignmentRequests(ctx context.Context, db *mongo.Database, ids, users []string, event, actor, now string, refresh RefreshOwner) ([]string, error) {
	users = util.DistinctIDs(users)
	if len(users) == 0 || event == "" {
		return nil, nil
	}
	return deleteAssetRequests(ctx, db, ids, actor, "", now, refresh, func(req bson.M) bool {
		owner, sub := bookingScope(req)
		return slices.Contains(users, text(req, "userId")) && events.AuthorizationEventID(owner, sub) == event
	})
}

func DeleteAssignmentScopeRequests(ctx context.Context, db *mongo.Database, assetOwner string, ids []string, owner, sub, actor, now string, refresh RefreshOwner) error {
	if assetOwner == "" || owner == "" || sub == "" {
		return nil
	}
	parent := events.AuthorizationEventID(owner, sub)
	_, err := deleteAssetRequests(ctx, db, ids, actor, assetOwner, now, refresh, func(req bson.M) bool {
		booked, stage := bookingScope(req)
		return sub == stage && (booked == owner || parent != "" && booked == parent)
	})
	return err
}

func requestKind(kind string) string {
	switch kind {
	case "invite", "manual":
		return kind
	}
	return "borrow"
}

func deduplicateRequests(requests []bson.M) bson.A {
	deleted, active := bson.A{}, bson.A{}
	seenDeleted := map[string]int{}
	seen := map[string]int{}
	for _, req := range requests {
		id := requestID(req)
		if deletedRequest(req) {
			if id == "" {
				continue
			}
			if i, ok := seenDeleted[id]; ok {
				deleted[i] = req
			} else {
				seenDeleted[id] = len(deleted)
				deleted = append(deleted, req)
			}
			continue
		}
		key := "id:" + id
		if id == "" {
			uid := text(req, "userId")
			owner, sub := bookingScope(req)
			booking, _ := req["booking"].(bson.M)
			if uid != "" && owner != "" && sub != "" {
				key = strings.Join([]string{requestKind(text(req, "requestKind")), uid, owner, sub, text(booking, "slotKey")}, ":")
			} else {
				key = "request:" + uid + ":" + text(req, "requestedAtIso")
			}
		}
		if i, ok := seen[key]; ok {
			if text(active[i].(bson.M), "status") != "accepted" || text(req, "status") == "accepted" {
				active[i] = req
			}
		} else {
			seen[key] = len(active)
			active = append(active, req)
		}
	}
	return append(deleted, active...)
}

func memberRequest(member, previous, user bson.M, now string) bson.M {
	uid, id := text(member, "userId"), requestID(previous)
	if id == "" {
		id = util.UUID()
	}
	name, initials, gender := uid, util.Initials(uid), "man"
	if user != nil {
		name, initials = text(user, "name"), text(user, "initials")
		if text(user, "gender") == "woman" {
			gender = "woman"
		}
	}
	status, note := "accepted", "Approved and synced with the plan."
	if text(member, "status") == "pending" {
		status, note = "pending", "Awaiting owner confirmation."
	}
	kind, at := "borrow", cmp.Or(text(member, "actionAtIso"), now)
	if previous != nil {
		kind = requestKind(text(previous, "requestKind"))
		at = text(previous, "requestedAtIso")
	} else if k := text(member, "requestKind"); k == "invite" || k == "waitlist-invite" {
		kind = "invite"
	}
	request := bson.M{"_id": id, "userId": uid, "name": name, "initials": initials, "gender": gender, "status": status, "note": note, "requestKind": kind}
	if at != "" {
		request["requestedAtIso"] = at
	}
	if previous["booking"] != nil {
		request["booking"] = previous["booking"]
	}
	return request
}

func requestProfiles(ctx context.Context, db *mongo.Database, ids []string) (map[string]bson.M, error) {
	users, err := store.Find[bson.M](ctx, db.Collection("users"), bson.M{"userId": bson.M{"$in": ids}}, options.Find().SetProjection(bson.M{"userId": 1, "name": 1, "initials": 1, "gender": 1, "status": 1, "profileStatus": 1, "affinity": 1, "workspaceGroupId": 1, "impressions.host": 1}))
	if err != nil {
		return nil, err
	}
	profiles := map[string]bson.M{}
	for _, user := range users {
		profiles[text(user, "userId")] = user
	}
	return profiles, nil
}

func SyncRequestsFromMembers(ctx context.Context, db *mongo.Database, current bson.M, members []bson.M) error {
	owner := text(current, "ownerUserId")
	byUser := map[string]bson.M{}
	ids := []string{owner}
	for _, member := range members {
		if uid := text(member, "userId"); uid != "" && uid != owner {
			if byUser[uid] == nil {
				ids = append(ids, uid)
			}
			byUser[uid] = member
		}
	}
	profiles, err := requestProfiles(ctx, db, ids)
	if err != nil {
		return err
	}
	now := util.ISO(time.Now())
	updated := map[string]bool{}
	requests := []bson.M{}
	for _, prior := range assetRequests(current) {
		uid := text(prior, "userId")
		member := byUser[uid]
		next := prior
		if !deletedRequest(prior) && text(prior, "requestKind") != "manual" && member != nil {
			updated[uid] = true
			if removedAssetMember(member) {
				next = maps.Clone(prior)
				next["status"] = "D"
			} else {
				next = memberRequest(member, prior, profiles[uid], now)
			}
		}
		requests = append(requests, next)
	}
	for _, uid := range ids[1:] {
		if !updated[uid] && !removedAssetMember(byUser[uid]) {
			requests = append(requests, memberRequest(byUser[uid], nil, profiles[uid], now))
		}
	}
	patch, err := memberRequestsPatch(ctx, db, current, requests, profiles[owner], now, owner)
	if err != nil {
		return err
	}
	return saveAssetRequests(ctx, db, current, patch)
}

func memberRequestsPatch(ctx context.Context, db *mongo.Database, current bson.M, requests []bson.M, ownerProfile bson.M, now, actor string) (bson.M, error) {
	patch := bson.M{"requests": deduplicateRequests(requests), "updatedDate": now, "updatedUser": actor}
	next := maps.Clone(current)
	maps.Copy(next, patch)
	var err error
	patch["affinity"], patch["boost"], err = affinity.AssetScores(ctx, db, next, ownerProfile)
	if err != nil {
		return nil, err
	}
	return patch, nil
}

func ResourceChanges(db *mongo.Database, outbox notify.NotificationDelivery, refresh RefreshOwner) events.ResourceChanges {
	return events.ResourceChanges{DB: db, Outbox: outbox, Details: ReferencedAssetDetails, Assignable: AssignableAssetDetails, DeleteRequests: func(ctx context.Context, assetOwner string, ids []string, owner, sub, actor, now string) error {
		return DeleteAssignmentScopeRequests(ctx, db, assetOwner, ids, owner, sub, actor, now, refresh)
	}}
}
