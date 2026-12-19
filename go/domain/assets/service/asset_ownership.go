package service

import (
	"context"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
)

func SharedAsset(ctx context.Context, db *mongo.Database, id string) (bson.M, error) {
	c := db.Collection("assets")
	projection := options.FindOne().SetProjection(bson.M{"assetId": 1, "type": 1, "city": 1, "title": 1, "details": 1, "subtitle": 1, "ownerUserId": 1, "imageUrl": 1, "sourceLink": 1})
	for _, filter := range []bson.M{{"_id": store.MongoID(id)}, {"assetId": id}} {
		row, err := store.One[bson.M](c.FindOne(ctx, filter, projection))
		if err != nil {
			return nil, err
		}
		if row != nil {
			return *row, nil
		}
	}
	return nil, nil
}

func FindByIDOrAssetID(ctx context.Context, db *mongo.Database, id string) (*bson.M, error) {
	return store.One[bson.M](db.Collection("assets").FindOne(ctx, bson.M{"$or": bson.A{bson.M{"_id": store.MongoID(id)}, bson.M{"assetId": id}}}, options.FindOne().SetProjection(bson.M{"title": 1, "ownerUserId": 1})))
}

func FindByOwnersAndIDs(ctx context.Context, db *mongo.Database, viewers, ids []string) ([]bson.M, error) {
	if len(ids) == 0 || len(viewers) == 0 {
		return nil, nil
	}
	return store.Find[bson.M](ctx, db.Collection("assets"), bson.M{"ownerUserId": bson.M{"$in": viewers}, "assetId": bson.M{"$in": ids}}, options.Find().SetProjection(bson.M{"ownerUserId": 1, "assetId": 1, "capacityTotal": 1, "requests.id": 1, "requests._id": 1, "requests.userId": 1, "requests.status": 1, "requests.booking.eventId": 1, "requests.booking.subEventId": 1}))
}
