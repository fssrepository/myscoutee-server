package service

import (
	"context"
	"time"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"

	"github.com/fssrepository/myscoutee-base/server/go/common/util"
)

func submission(user, key string) bson.M {
	now := util.ISO(time.Now())
	return bson.M{"_id": bson.NewObjectID(), "syncKey": key, "userId": user, "createdDate": now, "updatedDate": now, "createdUser": user, "updatedUser": user}
}

func SubmitFeedback(ctx context.Context, db *mongo.Database, user, category, subject, details string) (string, error) {
	row := submission(user, util.UUID())
	row["category"], row["subject"], row["details"] = category, subject, details
	_, err := db.Collection("userFeedback").InsertOne(ctx, row)
	return row["_id"].(bson.ObjectID).Hex(), err
}
