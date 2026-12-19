package config

import (
	"context"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

func EnsureIndexes(ctx context.Context, db *mongo.Database) error {
	if _, err := db.Collection("campaigns").Indexes().CreateMany(ctx, []mongo.IndexModel{
		{Keys: bson.D{{Key: "workspaceGroupId", Value: 1}, {Key: "status", Value: 1}, {Key: "ownerUserId", Value: 1}, {Key: "updatedAtIso", Value: -1}}, Options: options.Index().SetName("campaign_workspace_status_owner")},
		{Keys: bson.D{{Key: "imageUrls", Value: 1}}, Options: options.Index().SetName("campaign_images")},
		{Keys: bson.D{{Key: "attachments.url", Value: 1}}, Options: options.Index().SetName("campaign_attachments").SetSparse(true)},
	}); err != nil {
		return err
	}
	return nil
}
