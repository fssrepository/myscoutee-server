package service

import (
	"cmp"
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
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
)

func assetOwnerAction(ctx context.Context, db *mongo.Database, user bson.M, q dto.AssetDeleteRequest, key string) (bson.M, int) {
	actor, uid, id := AssetAccount(user), text(user, "userId"), strings.TrimSpace(q.AssetID)
	if actor == "" || uid == "" || id == "" || uid != strings.TrimSpace(q.UserID) {
		return nil, 403
	}
	for _, subject := range util.DistinctIDs([]string{uid, actor}) {
		ok, err := policy.Allows(ctx, db, key, subject, subject, id, nil)
		if err != nil {
			return nil, 503
		}
		if !ok {
			return nil, 403
		}
	}
	asset, err := store.One[bson.M](db.Collection("assets").FindOne(ctx, bson.M{"ownerUserId": actor, "assetId": id}))
	if err != nil {
		return nil, 503
	}
	if asset == nil || text(*asset, "ownerReleasedAtIso") != "" {
		return nil, 200
	}
	return *asset, 200
}

func availabilityNotification(ctx context.Context, db *mongo.Database, asset bson.M, actor string, restore bool) (*notify.NotificationIntent, error) {
	managers, err := responsibleUsers(ctx, db, asset)
	if err != nil {
		return nil, err
	}
	audience, err := loadAssetAudience(ctx, db, []bson.M{asset}, actor)
	if err != nil {
		return nil, err
	}
	var recipients []string
	for _, req := range assetRequests(asset) {
		if uid := text(req, "userId"); uid != "" && uid != actor && !deletedRequest(req) {
			recipients = append(recipients, uid)
		}
	}
	for _, uid := range managers {
		if uid != actor && assetUserActive(audience.users[uid]) {
			recipients = append(recipients, uid)
		}
	}
	if len(recipients) == 0 {
		return nil, nil
	}
	id, title := text(asset, "assetId"), cmp.Or(text(asset, "title"), "This asset")
	kind, heading, change, status, previous := "asset-unavailable", "Asset unavailable", " is no longer available.", "T", "A"
	if restore {
		kind, heading, change, status, previous = "asset-restored", "Asset restored", " is available again.", "A", "T"
	}
	const logo = "/assets/logo/heart.webp"
	return &notify.NotificationIntent{
		Type: kind, EntityType: "asset", EntityID: id, RecipientScope: "asset-affected-users", RecipientUserIDs: util.DistinctIDs(recipients),
		Title: heading, Body: title + change, ClickURL: "/game", IconURL: cmp.Or(text(asset, "imageUrl"), logo), BadgeURL: logo, Tag: kind + "-" + id,
		Payload: map[string]string{"assetId": id, "assetTitle": title, "assetStatus": status, "previousStatus": previous}, CreatedUser: actor,
	}, nil
}

func scoreAssetPatch(ctx context.Context, db *mongo.Database, asset, patch, owner bson.M) error {
	next := bson.M{}
	maps.Copy(next, asset)
	maps.Copy(next, patch)
	var err error
	patch["affinity"], patch["boost"], err = affinity.AssetScores(ctx, db, next, owner)
	return err
}
func changedAssetCard(ctx context.Context, db *mongo.Database, asset bson.M, actor string) (*dto.Asset, int) {
	audience, err := loadAssetAudience(ctx, db, []bson.M{asset}, actor)
	if err != nil {
		return nil, 503
	}
	detail, err := audience.detail(asset, actor, time.Now().UnixMilli())
	if err != nil {
		return nil, 503
	}
	return new(assetCard(detail)), 200
}

func (w AssetLifecycleWork) ChangeStatus(ctx context.Context, user bson.M, q dto.AssetDeleteRequest, restore bool) (*dto.Asset, bool, int) {
	db, actor := w.Outbox.DB, AssetAccount(user)
	key := "asset.delete"
	if restore {
		key = "asset.restore"
	}
	asset, status := assetOwnerAction(ctx, db, user, q, key)
	if asset == nil || restore != (text(asset, "status") == "T") {
		return nil, false, status
	}
	return w.applyStatus(ctx, asset, actor, restore)
}

func (w AssetLifecycleWork) applyStatus(ctx context.Context, asset bson.M, actor string, restore bool) (*dto.Asset, bool, int) {
	db := w.Outbox.DB
	now := util.ISO(time.Now())
	patch := bson.M{"updatedUser": actor, "updatedDate": now}
	unset := []string{"statusBeforeSuppression"}
	reason := "trashed"
	if restore {
		patch["status"] = "A"
		reason = ""
		unset = append(unset, "trashedAtIso")
		profiles, err := requestProfiles(ctx, db, []string{actor})
		if err != nil || scoreAssetPatch(ctx, db, asset, patch, profiles[actor]) != nil {
			return nil, false, 503
		}
	} else {
		patch["status"] = "T"
		patch["trashedAtIso"] = now
	}
	notice, err := availabilityNotification(ctx, db, asset, actor, restore)
	if err != nil || prepareAssetEffect(asset, patch, actor, reason, notice, []string{actor}) != nil {
		return nil, false, 503
	}
	next, err := updateAssetSnapshot(ctx, db, asset, patch, unset...)
	if err != nil {
		return nil, false, 503
	}
	if next == nil {
		return nil, false, 409
	}
	if err = w.Deliver(ctx, db, next); err != nil {
		return nil, false, 503
	}
	if !restore {
		return nil, true, 200
	}
	card, status := changedAssetCard(ctx, db, next, actor)
	return card, true, status
}
