package service

import (
	"context"
	"maps"
	"strings"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	policy "github.com/fssrepository/myscoutee-base/server/go/domain/access/security"
	notify "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/api"
	affinity "github.com/fssrepository/myscoutee-server/go/domain/affinity/service"
	"github.com/fssrepository/myscoutee-server/go/domain/assets/dto"
	events "github.com/fssrepository/myscoutee-server/go/domain/events/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
)

func managerAllowed(ctx context.Context, db *mongo.Database, user, asset bson.M) (bool, error) {
	const key = "asset.manager.promote.actor"
	uid, actor, id := text(user, "userId"), AssetAccount(user), text(asset, "assetId")
	audience, err := loadAssetAudience(ctx, db, []bson.M{asset}, actor)
	if err != nil || !audience.canManage(asset, actor) {
		return false, err
	}
	// The endpoint checks the signed-in profile. The asset service checks its account.
	if uid != actor {
		allowed := assetUserActive(user) && (text(asset, "ownerUserId") == actor || audience.managers[[2]string{id, uid}])
		ok, err := policy.Allows(ctx, db, key, uid, uid, id, map[string]bool{"actorCanManageAsset": allowed})
		if err != nil || !ok {
			return false, err
		}
	}
	return policy.Allows(ctx, db, key, actor, actor, id, map[string]bool{"actorCanManageAsset": true})
}

func managerRequests(asset, member, profile bson.M, now string, revoke bool) bson.A {
	target := text(member, "userId")
	promote := func(r bson.M) bson.M {
		req := memberRequest(member, r, profile, now)
		req["note"] = "Promoted to asset manager."
		return req
	}
	requests := bson.A{}
	matched := false
	for _, req := range assetRequests(asset) {
		if text(req, "userId") == target {
			if revoke {
				req = maps.Clone(req)
				req["note"] = "Borrow request approved by the owner."
			} else if !deletedRequest(req) {
				req = promote(req)
				matched = true
			}
		}
		requests = append(requests, req)
	}
	if !revoke && !matched {
		requests = append(requests, promote(nil))
	}
	return requests
}

func ChangeAssetManager(ctx context.Context, db *mongo.Database, user bson.M, q dto.AssetMakeManagerRequest, revoke bool, outbox notify.NotificationDelivery) (*dto.Asset, int) {
	actor, id, target := AssetAccount(user), strings.TrimSpace(q.AssetID), strings.TrimSpace(q.TargetUserID)
	if actor == "" || id == "" || strings.TrimSpace(q.UserID) != text(user, "userId") {
		return nil, 403
	}
	current, err := store.One[bson.M](db.Collection("assets").FindOne(ctx, bson.M{"assetId": id}))
	if err != nil {
		return nil, 503
	}
	if current == nil {
		return nil, 403
	}
	asset := *current
	allowed, err := managerAllowed(ctx, db, user, asset)
	if err != nil {
		return nil, 503
	}
	if !allowed {
		return nil, 403
	}
	owner := text(asset, "ownerUserId")
	if target == "" || target == actor || !revoke && target == owner {
		return nil, 200
	}
	existing, err := store.One[bson.M](db.Collection("activityMembers").FindOne(ctx, bson.M{"ownerType": "asset", "ownerId": id, "userId": target}))
	if err != nil {
		return nil, 503
	}
	var member bson.M
	if existing != nil {
		member = *existing
	}
	role := text(member, "role")
	acceptedManager := text(member, "status") == "accepted" && (role == "Manager" || role == "Admin")
	if revoke != acceptedManager {
		return nil, 200
	}
	if revoke && actor != owner && actor != text(member, "managerGrantedByUserId") {
		return nil, 200
	}
	profiles, err := requestProfiles(ctx, db, []string{target, owner})
	if err != nil {
		return nil, 503
	}
	now := util.ISO(time.Now())
	if !revoke {
		known := member != nil && text(member, "status") != "deleted"
		for _, req := range assetRequests(asset) {
			if !deletedRequest(req) && text(req, "userId") == target {
				known = true
				break
			}
		}
		if !known || !assetUserActive(profiles[target]) {
			return nil, 200
		}
	}
	projected := bson.M{"userId": target, "status": "accepted", "actionAtIso": now}
	patch := bson.M{"updatedUser": actor, "updatedDate": now, "requests": managerRequests(asset, projected, profiles[target], now, revoke)}
	if !revoke {
		err = scoreAssetPatch(ctx, db, asset, patch, profiles[owner])
		if err != nil {
			return nil, 503
		}
	}
	next, err := updateAssetSnapshot(ctx, db, asset, patch)
	if err != nil {
		return nil, 503
	}
	if next == nil {
		return nil, 200
	}
	var changed bool
	if revoke {
		changed, err = events.DeleteAssetMember(ctx, db, member)
	} else {
		promoted, writeErr := events.PromoteAssetMember(ctx, db, member, id, target, actor, now)
		changed, err = promoted != nil, writeErr
	}
	if err != nil {
		return nil, 503
	}
	if !changed {
		// A conditional write rejected the role change. Undo only this asset version.
		restore := bson.M{}
		var unset []string
		for key := range patch {
			if v, ok := asset[key]; ok {
				restore[key] = v
			} else {
				unset = append(unset, key)
			}
		}
		if _, err = updateAssetSnapshot(ctx, db, next, restore, unset...); err != nil {
			return nil, 503
		}
		return nil, 409
	}
	if syncAssetRequestProjection(ctx, db, asset, next) != nil || affinity.AssetRequestsChanged(ctx, db, id, actor) != nil {
		return nil, 503
	}
	audience, err := loadAssetAudience(ctx, db, []bson.M{next}, actor)
	if err != nil {
		return nil, 503
	}
	if notifyAssetManager(ctx, db, next, actor, target, text(profiles[target], "name"), revoke, audience, outbox) != nil {
		return nil, 503
	}
	detail, err := audience.detail(next, actor, time.Now().UnixMilli())
	if err != nil {
		return nil, 503
	}
	return new(assetCard(detail)), 200
}
