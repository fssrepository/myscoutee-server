package repository

import (
	"context"
	"errors"
	"regexp"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

var counterKey = regexp.MustCompile("^[a-zA-Z][a-zA-Z0-9_]{0,63}$")
var counterSource = regexp.MustCompile("^[a-zA-Z0-9_-]{1,100}$")

// The receipt and increments are written together so a lost acknowledgement is safe to retry.
func ApplyMenuChange(ctx context.Context, db *mongo.Database, user string, workspace *string, source string, revision int64, deltas bson.M) error {
	if !counterSource.MatchString(source) || revision < 1 || user == "" || len(deltas) == 0 || len(deltas) > 64 {
		return errors.New("invalid counter change")
	}
	receipt := "menuCounterVersions." + source
	filter := bson.M{"userId": user, "workspaceGroupId": workspace, receipt: revision - 1}
	if revision == 1 {
		filter[receipt] = bson.M{"$exists": false}
	}
	increments := bson.M{}
	for k, v := range deltas {
		if !counterKey.MatchString(k) {
			return errors.New("invalid counter key")
		}
		increments["menuCounters."+k] = v
	}
	users := db.Collection("users")
	result, err := users.UpdateOne(ctx, filter, bson.M{"$set": bson.M{receipt: revision}, "$inc": increments})
	if err != nil || result.MatchedCount > 0 {
		return err
	}
	filter[receipt] = bson.M{"$gte": revision}
	return users.FindOne(ctx, filter, options.FindOne().SetProjection(bson.M{"_id": 1})).Err()
}
