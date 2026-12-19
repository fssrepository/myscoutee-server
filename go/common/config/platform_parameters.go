package config

import (
	"context"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
)

func Parameters(ctx context.Context, db *mongo.Database, group *string, section string) (bson.M, error) {
	key := "default"
	if group != nil {
		key = *group
	}
	for _, filter := range []bson.M{{"key": key, "active": true}, {"key": key}} {
		cfg, err := store.One[bson.M](db.Collection("affinityConfigs").FindOne(ctx, filter, options.FindOne().SetSort(bson.D{{Key: "version", Value: -1}}).SetProjection(bson.M{section: 1})))
		if err != nil {
			return nil, err
		}
		if cfg != nil {
			settings, _ := (*cfg)[section].(bson.M)
			return settings, nil
		}
	}
	return nil, nil
}

func NotificationParameters(ctx context.Context, db *mongo.Database, group *string) (bson.M, error) {
	return Parameters(ctx, db, group, "notifications")
}
