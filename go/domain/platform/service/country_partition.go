package service

import (
	"context"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

func SupportedCountries(ctx context.Context, db *mongo.Database) ([]bson.M, error) {
	filter := bson.M{"geometry": bson.M{"$ne": nil}, "partitionKey": bson.M{"$nin": bson.A{nil, ""}}}
	return store.Find[bson.M](ctx, db.Collection("countryPartitions"), filter, options.Find().SetSort(bson.D{{Key: "countryCode", Value: 1}}).SetProjection(bson.M{"_id": 0, "countryCode": 1, "countryName": 1}))
}
