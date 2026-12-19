package service

import (
	"cmp"
	"context"
	"slices"
	"strings"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	policy "github.com/fssrepository/myscoutee-base/server/go/domain/access/security"
	notify "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/api"
	"github.com/fssrepository/myscoutee-server/go/domain/assets/dto"
	events "github.com/fssrepository/myscoutee-server/go/domain/events/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
)

type successors struct {
	ids         []string
	managers    bool
	profiles    map[string]bson.M
	ownerMember bson.M
}

func assetSuccessors(ctx context.Context, db *mongo.Database, asset bson.M) (successors, error) {
	var s successors
	owner := text(asset, "ownerUserId")
	rows, err := store.Find[bson.M](ctx, db.Collection("activityMembers"), bson.M{"ownerType": "asset", "ownerId": text(asset, "assetId")})
	if err != nil {
		return s, err
	}
	var managers, accepted []string
	for _, req := range assetRequests(asset) {
		if text(req, "status") == "accepted" {
			accepted = append(accepted, text(req, "userId"))
		}
	}
	for _, member := range rows {
		uid := text(member, "userId")
		if uid == owner {
			s.ownerMember = member
			continue
		}
		if text(member, "status") != "accepted" && text(member, "status") != "A" {
			continue
		}
		accepted = append(accepted, uid)
		if role := text(member, "role"); role == "Manager" || role == "Admin" {
			managers = append(managers, uid)
		}
	}
	s.profiles, err = requestProfiles(ctx, db, util.DistinctIDs(append(accepted, owner)))
	if err != nil {
		return s, err
	}
	active := func(ids []string) []string {
		return slices.DeleteFunc(util.DistinctIDs(ids), func(uid string) bool { return uid == owner || !assetUserActive(s.profiles[uid]) })
	}
	s.ids = active(managers)
	s.managers = len(s.ids) > 0
	if !s.managers {
		s.ids = active(accepted)
	}
	return s, nil
}

func (s successors) notice(asset bson.M, actor, now string, take bool) *notify.NotificationIntent {
	recipients := slices.DeleteFunc(slices.Clone(s.ids), func(id string) bool { return id == actor })
	if len(recipients) == 0 {
		return nil
	}
	title, id := cmp.Or(text(asset, "title"), "This asset"), text(asset, "assetId")
	name := text(s.profiles[actor], "name")
	kind, scope, subject := "asset-owner-left", "asset-members", "Asset needs a new owner"
	message := cmp.Or(name, "The Asset owner") + " left " + title + ". "
	payload := map[string]string{"assetId": id, "assetTitle": title, "previousOwnerUserId": text(asset, "ownerUserId")}
	tag := kind + "-" + id + "-" + now
	if take {
		kind, subject = "asset-takeover", "Asset responsibility changed"
		message = cmp.Or(name, "A member") + " took over responsibility for " + title + "."
		payload["ownerUserId"], payload["actorUserId"] = actor, actor
		tag = kind + "-" + id
	} else {
		payload["assetStatus"] = "UR"
		if s.managers {
			scope = "asset-active-managers"
			message += "An Asset Manager can take over responsibility."
		} else {
			message += "An accepted Asset Member can take over responsibility."
		}
	}
	const logo = "/assets/logo/heart.webp"
	return &notify.NotificationIntent{Type: kind, EntityType: "asset", EntityID: id, RecipientScope: scope, RecipientUserIDs: recipients, Title: subject, Body: message, ClickURL: "/game", IconURL: cmp.Or(text(asset, "imageUrl"), logo), BadgeURL: logo, Tag: tag, Payload: payload, CreatedUser: actor}
}

func (w AssetLifecycleWork) LeaveOwnership(ctx context.Context, user bson.M, q dto.AssetDeleteRequest) (*dto.Asset, int) {
	db, actor := w.Outbox.DB, AssetAccount(user)
	asset, status := assetOwnerAction(ctx, db, user, q, "asset.delete")
	if asset == nil || suppressedAsset(asset) {
		return nil, status
	}
	id := text(asset, "assetId")
	s, err := assetSuccessors(ctx, db, asset)
	if err != nil {
		return nil, 503
	}
	requests := bson.A{}
	for _, r := range assetRequests(asset) {
		if text(r, "userId") != actor {
			requests = append(requests, r)
		}
	}
	now := util.ISO(time.Now())
	patch := bson.M{"statusBeforeSuppression": text(asset, "status"), "status": "UR", "ownerReleasedAtIso": now, "updatedDate": now, "updatedUser": actor, "requests": requests}
	if prepareAssetEffect(asset, patch, actor, "owner-left", s.notice(asset, actor, now, false), append(s.ids, actor)) != nil {
		return nil, 503
	}
	next, err := updateAssetSnapshot(ctx, db, asset, patch)
	if err != nil {
		return nil, 503
	}
	if next == nil {
		return nil, 200
	}
	if s.ownerMember != nil {
		if _, err := events.DeleteAssetMember(ctx, db, s.ownerMember); err != nil {
			return nil, 503
		}
	}
	if syncAssetRequestProjection(ctx, db, asset, next) != nil {
		return nil, 503
	}
	if len(s.ids) == 0 && events.RemoveAssetFromResourceAssignments(ctx, db, id, actor, now) != nil {
		return nil, 503
	}
	if w.Deliver(ctx, db, next) != nil {
		return nil, 503
	}
	return changedAssetCard(ctx, db, next, actor)
}

func (w AssetLifecycleWork) TakeOver(ctx context.Context, user bson.M, q dto.AssetDeleteRequest) (*dto.Asset, int) {
	db, actor, uid, id := w.Outbox.DB, AssetAccount(user), text(user, "userId"), strings.TrimSpace(q.AssetID)
	if actor == "" || uid == "" || id == "" || uid != strings.TrimSpace(q.UserID) {
		return nil, 403
	}
	current, err := store.One[bson.M](db.Collection("assets").FindOne(ctx, bson.M{"assetId": id}))
	if err != nil {
		return nil, 503
	}
	if current == nil || text(*current, "status") != "UR" || text(*current, "ownerReleasedAtIso") == "" {
		return nil, 403
	}
	asset := *current
	owner := text(asset, "ownerUserId")
	s, err := assetSuccessors(ctx, db, asset)
	if err != nil {
		return nil, 503
	}
	for _, candidate := range util.DistinctIDs([]string{uid, actor}) {
		if !slices.Contains(s.ids, candidate) {
			return nil, 403
		}
		ok, err := policy.Allows(ctx, db, "asset.takeover", candidate, candidate, id, map[string]bool{"actorCanTakeOverAsset": true})
		if err != nil {
			return nil, 503
		}
		if !ok {
			return nil, 403
		}
	}
	restored := text(asset, "statusBeforeSuppression")
	if restored == "" || suppressedAsset(bson.M{"status": restored}) {
		restored = "A"
	}
	now := util.ISO(time.Now())
	patch := bson.M{"status": restored, "ownerUserId": actor, "updatedDate": now, "updatedUser": actor}
	if scoreAssetPatch(ctx, db, asset, patch, s.profiles[actor]) != nil || prepareAssetEffect(asset, patch, actor, "", s.notice(asset, actor, now, true), []string{owner, actor}) != nil {
		return nil, 503
	}
	next, err := updateAssetSnapshot(ctx, db, asset, patch, "ownerReleasedAtIso", "statusBeforeSuppression")
	if err != nil {
		return nil, 503
	}
	if next == nil {
		return nil, 200
	}
	_, err = db.Collection("assetRequests").UpdateMany(ctx, bson.M{"assetId": id, "ownerUserId": owner}, bson.M{"$set": bson.M{"ownerUserId": actor}})
	if err != nil || w.Deliver(ctx, db, next) != nil {
		return nil, 503
	}
	return changedAssetCard(ctx, db, next, actor)
}
