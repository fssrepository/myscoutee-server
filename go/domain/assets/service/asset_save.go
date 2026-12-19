package service

import (
	"cmp"
	"context"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	policy "github.com/fssrepository/myscoutee-base/server/go/domain/access/security"
	affinity "github.com/fssrepository/myscoutee-server/go/domain/affinity/service"
	"github.com/fssrepository/myscoutee-server/go/domain/assets/dto"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"strings"
	"time"
)

func assetOwnerID(ctx context.Context, db *mongo.Database, user bson.M, uid string) (string, error) {
	if uid == text(user, "userId") {
		return AssetAccount(user), nil
	}
	profile, err := store.One[bson.M](db.Collection("users").FindOne(ctx, bson.M{"userId": uid}, options.FindOne().SetProjection(bson.M{"accountUserId": 1})))
	if profile == nil {
		return uid, err
	}
	return cmp.Or(text(*profile, "accountUserId"), uid), nil
}

func (w AssetLifecycleWork) Upsert(ctx context.Context, user bson.M, q dto.AssetUpsertRequest) (*dto.Asset, int) {
	if q.Asset == nil || !ValidAssetType(strings.TrimSpace(q.Asset.Type)) {
		return nil, 200
	}
	return w.saveAsset(ctx, user, dto.AssetRequestsSaveRequest{UserID: q.UserID, AssetID: q.Asset.ID, Requests: q.Asset.Requests}, q.Asset)
}

func (w AssetLifecycleWork) SaveRequests(ctx context.Context, user bson.M, q dto.AssetRequestsSaveRequest) (*dto.Asset, int) {
	return w.saveAsset(ctx, user, q, nil)
}

func (w AssetLifecycleWork) saveAsset(ctx context.Context, user bson.M, q dto.AssetRequestsSaveRequest, editor *dto.AssetWrite) (*dto.Asset, int) {
	db, actor := w.Outbox.DB, AssetAccount(user)
	id, uid := strings.TrimSpace(q.AssetID), strings.TrimSpace(q.UserID)
	if actor == "" || id == "" || uid == "" {
		return nil, 200
	}
	owner, err := assetOwnerID(ctx, db, user, uid)
	if err != nil {
		return nil, 503
	}
	filter := bson.M{"assetId": id, "ownerUserId": owner}
	lookup := filter
	if editor != nil {
		lookup = bson.M{"assetId": id}
	}
	row, err := store.One[bson.M](db.Collection("assets").FindOne(ctx, lookup))
	if err != nil {
		return nil, 503
	}
	var before bson.M
	key := "asset.create"
	if row != nil && text(*row, "ownerUserId") == owner {
		before = *row
		key = "asset.edit"
	} else if editor == nil {
		return nil, 200
	}
	full, err := policy.Allows(ctx, db, key, actor, owner, id, nil)
	if err != nil {
		return nil, 503
	}
	full = full && text(before, "ownerReleasedAtIso") == ""
	if before == nil {
		if !full {
			return nil, 200
		}
		if row != nil {
			return nil, 409
		}
	}
	profiles, err := requestProfiles(ctx, db, []string{owner})
	if err != nil {
		return nil, 503
	}
	profile := profiles[owner]
	var patch bson.M
	if full && editor != nil {
		patch, err = assetDocument(ctx, db, owner, profile, before, editor, true)
		if err != nil {
			return nil, 503
		}
		if patch == nil {
			return nil, 200
		}
	} else {
		requests, err := normalizedRequests(q.Requests)
		if err != nil {
			return nil, 400
		}
		patch = bson.M{"requests": requests, "updatedDate": util.ISO(time.Now()), "updatedUser": owner, "workspaceGroupId": optional(text(profile, "workspaceGroupId"))}
	}
	if before != nil {
		preserveRequestAudits(before, patch, full)
		allowed, err := allowRequestChanges(ctx, db, user, before, patch, full)
		if err != nil {
			return nil, 503
		}
		if !allowed {
			return nil, 200
		}
		if (!full || editor == nil) && scoreAssetPatch(ctx, db, before, patch, profile) != nil {
			return nil, 503
		}
	}
	payments, code := requestPayments(ctx, db, before, patch, "")
	if code != 200 {
		return nil, code
	}
	saved, code := persistAsset(ctx, db, before, patch)
	if code != 200 {
		return nil, code
	}
	if full {
		if code = w.Moderate(ctx, db, saved); code != 200 {
			return nil, code
		}
		fresh, err := store.One[bson.M](db.Collection("assets").FindOne(ctx, filter))
		if err != nil {
			return nil, 503
		}
		if fresh != nil {
			saved = *fresh
		}
	}
	change := ScopedAssetChange{Before: before, After: saved}
	if syncAssetRequestProjection(ctx, db, before, saved) != nil || change.Notify(ctx, db, "", "", actor, w.Outbox) != nil || affinity.AssetRequestsChanged(ctx, db, id, owner) != nil {
		return nil, 503
	}
	if code = payments.Apply(ctx, db, text(saved, "title"), w.Outbox.Demo); code != 200 {
		return nil, code
	}
	if w.Refresh(ctx, db, owner) != nil {
		return nil, 503
	}
	return changedAssetCard(ctx, db, saved, owner)
}
