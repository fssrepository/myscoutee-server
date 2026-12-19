package service

import (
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
)

// Request IDs and membership lookups are scoped by the logical asset ID alone.
func checkNewAssetIDs(ctx context.Context, db *mongo.Database, ids []string) int {
	if len(ids) == 0 {
		return 200
	}
	row, err := store.One[bson.M](db.Collection("assets").FindOne(ctx, bson.M{"assetId": bson.M{"$in": ids}}, options.FindOne().SetProjection(bson.M{"_id": 1})))
	if err != nil {
		return 503
	}
	if row != nil {
		return 409
	}
	return 200
}

func (w AssetLifecycleWork) Replace(ctx context.Context, user bson.M, q dto.AssetReplaceRequest) ([]string, int) {
	db, owner, uid := w.Outbox.DB, AssetAccount(user), text(user, "userId")
	if owner == "" || uid == "" || uid != strings.TrimSpace(q.UserID) {
		return nil, 403
	}
	for _, subject := range util.DistinctIDs([]string{uid, owner}) {
		ok, err := policy.Allows(ctx, db, "asset.replace", subject, subject, subject, nil)
		if err != nil {
			return nil, 503
		}
		if !ok {
			return nil, 403
		}
	}
	rows, err := store.Find[bson.M](ctx, db.Collection("assets"), bson.M{"ownerUserId": owner})
	if err != nil {
		return nil, 503
	}
	profiles, err := requestProfiles(ctx, db, []string{owner})
	if err != nil {
		return nil, 503
	}
	current := map[string]bson.M{}
	for _, row := range rows {
		current[text(row, "assetId")] = row
	}
	retained := map[string]bool{}
	patches := []bson.M{}
	var newIDs []string
	for _, card := range q.Assets {
		if card == nil {
			continue
		}
		id := strings.TrimSpace(card.ID)
		patch, err := assetDocument(ctx, db, owner, profiles[owner], current[id], card, false)
		if err != nil {
			return nil, 503
		}
		if patch == nil {
			continue
		}
		if retained[id] {
			return nil, 409
		}
		retained[id] = true
		if current[id] == nil {
			newIDs = append(newIDs, id)
		}
		patches = append(patches, patch)
	}
	if status := checkNewAssetIDs(ctx, db, newIDs); status != 200 {
		return nil, status
	}
	var trashed []string
	for _, patch := range patches {
		id := text(patch, "assetId")
		before := current[id]
		saved, status := persistAsset(ctx, db, before, patch)
		if status != 200 {
			return trashed, status
		}
		if syncAssetRequestProjection(ctx, db, before, saved) != nil || affinity.AssetRequestsChanged(ctx, db, id, owner) != nil {
			return trashed, 503
		}
	}
	for _, row := range rows {
		id := text(row, "assetId")
		if retained[id] || text(row, "status") == "T" {
			continue
		}
		if _, _, status := w.applyStatus(ctx, row, owner, false); status != 200 {
			return trashed, status
		}
		trashed = append(trashed, id)
	}
	if w.Refresh(ctx, db, owner) != nil {
		return trashed, 503
	}
	return trashed, 200
}
