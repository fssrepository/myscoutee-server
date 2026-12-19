package service

import (
	"context"
	"errors"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	notify "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/api"
	access "github.com/fssrepository/myscoutee-server/go/domain/access/security"
	events "github.com/fssrepository/myscoutee-server/go/domain/events/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"maps"
	"slices"
)

// A nil users list clears all non-owner members of a removed assignment.
func clearAssetMembers(ctx context.Context, db *mongo.Database, ids, users []string, actor, now string, synced map[string]string) error {
	if len(ids) == 0 {
		return nil
	}
	assets, err := store.Find[bson.M](ctx, db.Collection("assets"), bson.M{"assetId": bson.M{"$in": ids}})
	if err != nil {
		return err
	}
	byID := map[string]bson.M{}
	for _, asset := range assets {
		byID[text(asset, "assetId")] = asset
	}
	collection := db.Collection("activityMembers")
	members, err := store.Find[bson.M](ctx, collection, bson.M{"ownerType": "asset", "ownerId": bson.M{"$in": ids}})
	if err != nil {
		return err
	}
	grouped := map[string][]bson.M{}
	changed := map[string]bool{}
	fields := events.DeletedMemberFields(actor, now)
	writes := []mongo.WriteModel{}
	for _, m := range members {
		id, uid := text(m, "ownerId"), text(m, "userId")
		asset := byID[id]
		if asset == nil {
			continue
		}
		owner := text(asset, "ownerUserId")
		if uid != "" && uid != owner && text(m, "status") != "deleted" && (users != nil && slices.Contains(users, uid) || users == nil && owner != "") {
			filter := bson.M{"_id": m["_id"], "ownerType": "asset", "ownerId": id, "userId": uid, "status": m["status"]}
			writes = append(writes, mongo.NewUpdateOneModel().SetFilter(filter).SetUpdate(bson.M{"$set": fields}))
			maps.Copy(m, fields)
			changed[id] = true
		}
		grouped[id] = append(grouped[id], m)
	}
	if len(writes) == 0 {
		return nil
	}
	result, err := collection.BulkWrite(ctx, writes)
	if err != nil {
		return err
	}
	if result.MatchedCount != int64(len(writes)) {
		return errors.New("asset membership changed concurrently")
	}
	for _, id := range ids {
		if len(grouped[id]) == 0 || users == nil && !changed[id] {
			continue
		}
		if err := SyncRequestsFromMembers(ctx, db, byID[id], grouped[id]); err != nil {
			return err
		}
		synced[id] = text(byID[id], "ownerUserId")
	}
	return nil
}

// Remove event requests before updating the membership and the manager of each assignment.
func RemoveEventMembers(ctx context.Context, db *mongo.Database, event string, users []string, user bson.M, now string, outbox notify.NotificationDelivery, refresh RefreshOwner) (map[string]string, error) {
	users = util.DistinctIDs(users)
	if len(users) == 0 || event == "" {
		return nil, nil
	}
	records, err := events.EventResourceRecords(ctx, db, event)
	if err != nil || len(records) == 0 {
		return nil, err
	}
	actor := text(user, "userId")
	ids := []string{}
	for _, r := range records {
		ids = append(ids, events.ReferencedAssetIDs(r)...)
	}
	ids = util.DistinctIDs(ids)
	changed, err := DeleteEventAssignmentRequests(ctx, db, ids, users, event, actor, now, refresh)
	if err != nil {
		return nil, err
	}
	seen := map[[2]string]bool{}
	for _, r := range records {
		scope := [2]string{text(r, "ownerId"), text(r, "subEventId")}
		if seen[scope] || !slices.ContainsFunc(events.ReferencedAssetIDs(r), func(id string) bool { return slices.Contains(changed, id) }) {
			continue
		}
		if err := events.RefreshResourceMetricsForScope(ctx, db, scope[0], scope[1], actor); err != nil {
			return nil, err
		}
		seen[scope] = true
	}
	synced := map[string]string{}
	if err := clearAssetMembers(ctx, db, ids, users, actor, now, synced); err != nil {
		return nil, err
	}
	allowed, err := access.EventMemberAllowed(ctx, db, "resource.assign.cleanup", event, user)
	if err != nil || !allowed {
		return synced, err
	}
	// A cancelled pending loan may already have removed an assignment.
	records, err = events.EventResourceRecords(ctx, db, event)
	if err != nil {
		return nil, err
	}
	removed := []string{}
	scopes := [][2]string{}
	for _, r := range records {
		ended, updated, err := events.CleanupManagedResources(ctx, db, r, users, actor, now, outbox)
		if err != nil {
			return nil, err
		}
		if !updated {
			continue
		}
		owner, sub := text(r, "ownerId"), text(r, "subEventId")
		if err := DeleteAssignmentScopeRequests(ctx, db, text(r, "assetOwnerUserId"), ended, owner, sub, actor, now, refresh); err != nil {
			return nil, err
		}
		removed = append(removed, ended...)
		scope := [2]string{owner, sub}
		if !slices.Contains(scopes, scope) {
			scopes = append(scopes, scope)
		}
	}
	if err := events.RefreshResourceProjections(ctx, db, scopes); err != nil {
		return nil, err
	}
	return synced, clearAssetMembers(ctx, db, util.DistinctIDs(removed), nil, actor, now, synced)
}
