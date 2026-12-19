package service

import (
	"context"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
)

func ResourcesForOwners(ctx context.Context, db *mongo.Database, viewers, ids []string) ([]bson.M, error) {
	if len(ids) == 0 || len(viewers) == 0 {
		return nil, nil
	}
	return store.Find[bson.M](ctx, db.Collection("activityResources"), bson.M{"ownerId": bson.M{"$in": ids}, "assetOwnerUserId": bson.M{"$in": viewers}, "status": bson.M{"$ne": "D"}}, options.Find().SetProjection(bson.M{"ownerId": 1, "subEventId": 1, "recordId": 1, "assetOwnerUserId": 1, "assetAssignmentIds": 1, "assetSettingsByType": 1, "supplyContributionEntriesByAssetId": 1}))
}

func StagesForOwners(ctx context.Context, db *mongo.Database, ids []string) ([]bson.M, error) {
	if len(ids) == 0 {
		return nil, nil
	}
	return store.Find[bson.M](ctx, db.Collection("activitySubEventStageRuntime"), bson.M{"ownerId": bson.M{"$in": ids}, "status": bson.M{"$ne": "D"}}, options.Find().SetProjection(bson.M{"ownerId": 1, "subEventId": 1, "groupsCount": 1}))
}
