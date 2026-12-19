package service

import (
	"cmp"
	"context"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	events "github.com/fssrepository/myscoutee-server/go/domain/events/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"maps"
	"time"
)

type ScopedAssetChange struct {
	Before, After bson.M
}

func managedAsset(ctx context.Context, db *mongo.Database, id, event, stage, actor string) (bson.M, int) {
	if actor == "" || id == "" || event == "" || stage == "" {
		return nil, 403
	}
	var asset bson.M
	err := db.Collection("assets").FindOne(ctx, bson.M{"assetId": id, "status": bson.M{"$ne": "T"}}).Decode(&asset)
	if err == mongo.ErrNoDocuments {
		return nil, 403
	}
	if err != nil {
		return nil, 503
	}
	if text(asset, "ownerUserId") == actor {
		return asset, 200
	}
	err = db.Collection("activityMembers").FindOne(ctx, bson.M{"ownerType": "asset", "ownerId": id, "userId": actor, "status": "accepted", "role": bson.M{"$in": bson.A{"Manager", "Admin"}}}).Err()
	if err == nil {
		return asset, 200
	}
	if err != mongo.ErrNoDocuments {
		return nil, 503
	}
	manager, err := events.ScopedAssetManager(ctx, db, id, event, stage)
	if err != nil {
		return nil, 503
	}
	if manager != actor {
		return nil, 403
	}
	return asset, 200
}

func scopedRequest(member, previous, profile, booking bson.M, now string) bson.M {
	req := memberRequest(member, previous, profile, now)
	if profile == nil {
		for _, k := range []string{"name", "initials", "gender"} {
			req[k] = text(member, k)
		}
	}
	if note := text(member, "statusText"); note != "" {
		req["note"] = note
	}
	if text(req, "requestedAtIso") == "" {
		req["requestedAtIso"] = cmp.Or(text(member, "actionAtIso"), now)
	}
	if req["booking"] == nil {
		req["booking"] = booking
	}
	return req
}

func replaceScopedRequests(current bson.M, event, stage string, members []bson.M, profiles map[string]bson.M, now string) ([]bson.M, int) {
	owner := text(current, "ownerUserId")
	byKey := map[string]int{}
	byUser := map[string][]int{}
	for i, m := range members {
		uid, key := text(m, "userId"), text(m, "id")
		if uid == "" || uid == owner {
			continue
		}
		if key != "" {
			if _, dup := byKey[key]; dup {
				return nil, 409
			}
			byKey[key] = i
		}
		byUser[uid] = append(byUser[uid], i)
	}
	active := map[string]int{}
	var window bson.M
	rows := assetRequests(current)
	for _, req := range rows {
		if root, sub := bookingScope(req); root == event && sub == stage && !deletedRequest(req) {
			if window == nil {
				window, _ = req["booking"].(bson.M)
			}
			active[text(req, "userId")]++
		}
	}
	// A new member shares the booking window, never another person's payment or consent.
	booking := bson.M{"eventId": event, "subEventId": stage, "slotKey": stage, "quantity": 1, "acceptedPolicyIds": bson.A{}}
	for _, key := range []string{"eventTitle", "subEventTitle", "slotKey", "slotLabel", "timeframe", "startAtIso", "endAtIso"} {
		if value, ok := window[key]; ok {
			booking[key] = value
		}
	}
	retained := make([]bool, len(members))
	result := make([]bson.M, 0, len(rows))
	for _, prev := range rows {
		root, sub := bookingScope(prev)
		if root != event || sub != stage {
			result = append(result, prev)
			continue
		}
		uid := text(prev, "userId")
		i, ok := byKey[requestID(prev)]
		if ok && text(members[i], "userId") != uid {
			return nil, 409
		}
		if !ok && active[uid] == 1 && len(byUser[uid]) == 1 && !deletedRequest(prev) {
			i, ok = byUser[uid][0], true
		}
		if ok {
			retained[i] = true
		}
		next := prev
		// Keep manual rows and the successor's own booking after a take-over.
		if !deletedRequest(prev) && text(prev, "requestKind") != "manual" && uid != owner {
			if !ok || removedAssetMember(members[i]) {
				next = maps.Clone(prev)
				next["status"] = "D"
			} else {
				next = scopedRequest(members[i], prev, profiles[uid], booking, now)
			}
		}
		result = append(result, next)
	}
	for i, m := range members {
		uid := text(m, "userId")
		if uid != "" && uid != owner && !retained[i] && !removedAssetMember(m) {
			result = append(result, scopedRequest(m, nil, profiles[uid], booking, now))
		}
	}
	return result, 200
}

func ReplaceScopedAssetMembers(ctx context.Context, db *mongo.Database, id, event, stage, actor string, members []bson.M) (*ScopedAssetChange, int) {
	current, code := managedAsset(ctx, db, id, event, stage, actor)
	if code != 200 {
		return nil, code
	}
	owner := text(current, "ownerUserId")
	ids := []string{owner}
	for _, m := range members {
		ids = append(ids, text(m, "userId"))
	}
	profiles, err := requestProfiles(ctx, db, util.DistinctIDs(ids))
	if err != nil {
		return nil, 503
	}
	now := util.ISO(time.Now())
	requests, code := replaceScopedRequests(current, event, stage, members, profiles, now)
	if code != 200 {
		return nil, code
	}
	return saveScopedAssetRequests(ctx, db, current, requests, profiles[owner], now, actor)
}

// Apply a single verified action without replacing sibling requests in the same booking.
func ApplyScopedMember(ctx context.Context, db *mongo.Database, m *events.ManagedMemberAction, next bson.M) (*ScopedAssetChange, int) {
	rows := assetRequests(m.Asset)
	key := text(m.Current, "syncKey")
	owner := text(m.Asset, "ownerUserId")
	for i, row := range rows {
		if text(row, "userId") != m.Target || deletedRequest(row) || !events.ScopedAssetRequest(row, m.Event, m.Stage) || cmp.Or(requestID(row), "asset-scope-request:"+m.ID+":"+m.Target) != key {
			continue
		}
		if text(row, "requestKind") == "manual" || owner == m.Target {
			return nil, 200
		}
		profiles, err := requestProfiles(ctx, db, []string{owner, m.Target})
		if err != nil {
			return nil, 503
		}
		now := text(next, "updatedDate")
		if removedAssetMember(next) {
			rows[i] = maps.Clone(row)
			rows[i]["status"] = "D"
		} else {
			rows[i] = scopedRequest(next, row, profiles[m.Target], nil, now)
		}
		return saveScopedAssetRequests(ctx, db, m.Asset, rows, profiles[owner], now, m.Actor)
	}
	return nil, 409
}

func saveScopedAssetRequests(ctx context.Context, db *mongo.Database, current bson.M, requests []bson.M, ownerProfile bson.M, now, actor string) (*ScopedAssetChange, int) {
	patch, err := memberRequestsPatch(ctx, db, current, requests, ownerProfile, now, actor)
	if err != nil || saveAssetRequests(ctx, db, current, patch) != nil {
		return nil, 503
	}
	after := maps.Clone(current)
	maps.Copy(after, patch)
	return &ScopedAssetChange{Before: current, After: after}, 200
}
