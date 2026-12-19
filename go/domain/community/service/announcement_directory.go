package service

import (
	"context"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
)

func Announcement(ctx context.Context, db *mongo.Database, id string) (*bson.M, error) {
	return store.One[bson.M](db.Collection("communityAnnouncements").FindOne(ctx, bson.M{"_id": store.MongoID(id)}, options.FindOne().SetProjection(bson.M{"communityId": 1, "status": 1})))
}
