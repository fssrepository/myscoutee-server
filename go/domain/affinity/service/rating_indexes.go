package service

import (
	"context"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

func InitializeRatings(ctx context.Context, db *mongo.Database) error {
	if _, err := db.Collection("userRates").Indexes().CreateMany(ctx, []mongo.IndexModel{
		{Keys: bson.D{{Key: "syncKey", Value: 1}}, Options: options.Index().SetName("user_rate_sync_key").SetUnique(true).SetSparse(true)},
		{Keys: bson.D{{Key: "ownerUserId", Value: 1}, {Key: "mode", Value: 1}, {Key: "updatedDate", Value: -1}}, Options: options.Index().SetName("user_rate_owner_mode_updated_v2")},
		{Keys: bson.D{{Key: "relatedUserId", Value: 1}, {Key: "updatedDate", Value: -1}}, Options: options.Index().SetName("user_rate_primary_lookup_v2")},
		{Keys: bson.D{{Key: "secondaryRelatedUserId", Value: 1}, {Key: "updatedDate", Value: -1}}, Options: options.Index().SetName("user_rate_secondary_lookup_v2").SetSparse(true)},
		{Keys: bson.D{{Key: "ownerUserId", Value: 1}, {Key: "relatedUserId", Value: 1}, {Key: "secondaryRelatedUserId", Value: 1}, {Key: "mode", Value: 1}}, Options: options.Index().SetName("user_rate_owner_primary_mode_v2")},
		{Keys: bson.D{{Key: "ownerUserId", Value: 1}, {Key: "mode", Value: 1}, {Key: "relatedUserId", Value: 1}, {Key: "secondaryRelatedUserId", Value: 1}, {Key: "campaignId", Value: 1}}, Options: options.Index().SetName("user_rate_owner_mode_target_campaign_unique_v2").SetUnique(true)},
		{Keys: bson.D{{Key: "relatedUserId", Value: 1}, {Key: "secondaryRelatedUserId", Value: 1}, {Key: "mode", Value: 1}}, Options: options.Index().SetName("user_rate_pair_lookup_v2")},
	}); err != nil {
		return err
	}
	if _, err := db.Collection("userAffinityEdges").Indexes().CreateMany(ctx, []mongo.IndexModel{
		{Keys: bson.D{{Key: "pairKey", Value: 1}}, Options: options.Index().SetName("user_affinity_edge_pair_key").SetUnique(true)},
		{Keys: bson.D{{Key: "leftUserId", Value: 1}, {Key: "rightUserId", Value: 1}}, Options: options.Index().SetName("user_affinity_edge_left_right").SetUnique(true)},
		{Keys: bson.D{{Key: "leftUserId", Value: 1}, {Key: "edgeWeight", Value: -1}}, Options: options.Index().SetName("user_affinity_edge_left_weight")},
		{Keys: bson.D{{Key: "rightUserId", Value: 1}, {Key: "edgeWeight", Value: -1}}, Options: options.Index().SetName("user_affinity_edge_right_weight")},
	}); err != nil {
		return err
	}
	if _, err := db.Collection("campaignRatingSummaries").Indexes().CreateMany(ctx, []mongo.IndexModel{
		{Keys: bson.D{{Key: "leftUserId", Value: 1}}, Options: options.Index().SetName("leftUserId_1")},
		{Keys: bson.D{{Key: "rightUserId", Value: 1}}, Options: options.Index().SetName("rightUserId_1")},
	}); err != nil {
		return err
	}
	if err := RebuildPairRatings(ctx, db, nil); err != nil {
		return err
	}
	if err := backfillCampaignRatings(ctx, db); err != nil {
		return err
	}
	return backfillHomeRatings(ctx, db)
}
