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
)

// ScopedAssetManager returns only an explicit manager for writes.
func ScopedAssetManager(ctx context.Context, db *mongo.Database, id, event, stage string) (string, error) {
	return resolveScopedManager(ctx, db, id, event, stage, false)
}

func resolveScopedManager(ctx context.Context, db *mongo.Database, id, event, stage string, displayFallback bool) (string, error) {
	rows, err := store.Find[bson.M](ctx, db.Collection("activityResources"), bson.M{"ownerId": event, "subEventId": stage, "status": bson.M{"$ne": "D"}}, options.Find().SetProjection(bson.M{"assetSettingsByType": 1, "assetAssignmentIds": 1, "assetOwnerUserId": 1}))
	if err != nil {
		return "", err
	}
	for _, row := range rows {
		settings, _ := row["assetSettingsByType"].(bson.M)
		for _, assets := range settings {
			group, _ := assets.(bson.M)
			entry, _ := group[id].(bson.M)
			if uid := memberText(entry, "addedByUserId"); uid != "" {
				return uid, nil
			}
		}
		if !displayFallback {
			continue
		}
		assignments, _ := row["assetAssignmentIds"].(bson.M)
		if uid := memberText(row, "assetOwnerUserId"); uid != "" {
			for _, assets := range assignments {
				if slices.Contains(accounts.ProfileStrings(assets), id) {
					return uid, nil
				}
			}
		}
	}
	return "", nil
}

func scopedAssetMembers(ctx context.Context, db *mongo.Database, id, event, stage, request string, pending bool, rows []bson.M) ([]bson.M, error) {
	events := []string{event}
	if base, _, ok := strings.Cut(event, ":slot:"); ok && base != "" && !strings.Contains(event, ":"+stage+":") {
		events = append(events, base)
	}
	conditions := bson.A{
		bson.M{"$in": bson.A{"$$request.booking.eventId", events}},
		bson.M{"$eq": bson.A{"$$request.booking.subEventId", stage}},
		bson.M{"$ne": bson.A{"$$request.status", "D"}},
		bson.M{"$ne": bson.A{"$$request.status", "deleted"}},
	}
	if request != "" {
		conditions = append(conditions, bson.M{"$eq": bson.A{"$$request._id", request}})
	}
	if pending {
		conditions = append(conditions, bson.M{"$eq": bson.A{"$$request.status", "pending"}})
	}
	selected := bson.M{"$filter": bson.M{"input": bson.M{"$ifNull": bson.A{"$requests", bson.A{}}}, "as": "request", "cond": bson.M{"$and": conditions}}}
	cursor, err := db.Collection("assets").Aggregate(ctx, bson.A{bson.M{"$match": bson.M{"assetId": id}}, bson.M{"$project": bson.M{"requests": selected, "ownerUserId": 1, "ownerReleasedAtIso": 1, "updatedDate": 1, "createdDate": 1, "title": 1, "city": 1}}})
	if err != nil {
		return nil, err
	}
	defer cursor.Close(ctx)
	if !cursor.Next(ctx) {
		return nil, cursor.Err()
	}
	var asset bson.M
	if err := cursor.Decode(&asset); err != nil {
		return nil, err
	}
	return scopedAssetRoster(ctx, db, asset, id, event, stage, request, pending, rows)
}

func scopedAssetRoster(ctx context.Context, db *mongo.Database, asset bson.M, id, event, stage, request string, pending bool, rows []bson.M) ([]bson.M, error) {
	manager, err := resolveScopedManager(ctx, db, id, event, stage, true)
	if err != nil {
		return nil, err
	}
	owner := memberText(asset, "ownerUserId")
	byUser := map[string]bson.M{}
	for _, row := range rows {
		user := memberText(row, "userId")
		if previous := byUser[user]; previous == nil || util.SortableDate(memberText(row, "updatedDate")) >= util.SortableDate(memberText(previous, "updatedDate")) {
			byUser[user] = row
		}
	}
	result := []bson.M{}
	now := util.ISO(time.Now())
	if request == "" && !pending && owner != "" && owner == manager && memberText(asset, "ownerReleasedAtIso") == "" {
		action := cmp.Or(memberText(asset, "updatedDate"), memberText(asset, "createdDate"), now)
		result = append(result, bson.M{"syncKey": "asset-scope-owner:" + id + ":" + event + ":" + stage, "ownerType": "asset", "ownerId": id, "userId": owner, "role": "Manager", "status": "accepted", "organizerOnly": byUser[owner]["organizerOnly"] == true, "actionAtIso": action, "metAtIso": action, "metWhere": cmp.Or(memberText(asset, "city"), memberText(asset, "title"))})
	}
	requests, _ := asset["requests"].(bson.A)
	for _, v := range requests {
		r, _ := v.(bson.M)
		uid := memberText(r, "userId")
		if uid == "" || uid == owner {
			continue
		}
		stored := byUser[uid]
		status := memberStatus(r)
		managed := status == "accepted" && stored != nil && memberStatus(stored) == "accepted" && slices.Contains([]string{"Admin", "Manager"}, memberText(stored, "role"))
		role := "Member"
		if managed || uid == manager {
			role = "Manager"
		}
		action := cmp.Or(memberText(r, "requestedAtIso"), now)
		if managed {
			action = cmp.Or(memberText(stored, "actionAtIso"), action)
		}
		m := bson.M{"syncKey": cmp.Or(memberID(r), memberText(r, "id"), "asset-scope-request:"+id+":"+uid), "ownerType": "asset", "ownerId": id, "userId": uid, "role": role, "status": status, "organizerOnly": stored["organizerOnly"] == true, "actionAtIso": action, "metAtIso": action, "metWhere": memberText(asset, "title")}
		if managed {
			m["updatedDate"] = cmp.Or(memberText(stored, "updatedDate"), action)
			m["managerGrantedByUserId"] = stored["managerGrantedByUserId"]
		}
		if status == "pending" {
			m["pendingSource"], m["requestKind"] = "admin", "invite"
			if strings.EqualFold(memberText(r, "requestKind"), "borrow") {
				m["pendingSource"], m["requestKind"] = "member", "join"
			}
		}
		result = append(result, m)
	}
	return result, nil
}
