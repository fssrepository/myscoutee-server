package service

import (
	"context"
	"maps"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	"github.com/fssrepository/myscoutee-base/server/go/common/util"
)

func SubmitReport(ctx context.Context, db *mongo.Database, user, key string, draft bson.M) (string, error) {
	row := submission(user, key)
	maps.Copy(row, draft)
	id := row["_id"].(bson.ObjectID).Hex()
	return saveReport(ctx, db, key, id, row)
}

func SubmitGroupReport(ctx context.Context, db *mongo.Database, user, group, details string, g bson.M) (string, error) {
	key := "community:" + util.NameUUID(user+"\n"+group+"\n"+details)
	row := submission(user, key)
	id := util.UUID()
	row["_id"], row["targetUserId"], row["handle"] = id, g["ownerUserId"], g["name"]
	row["reason"], row["details"] = "groups.report", details
	row["sourceType"], row["sourceId"], row["sourceText"] = "community", group, g["name"]
	return saveReport(ctx, db, key, id, row)
}

func saveReport(ctx context.Context, db *mongo.Database, key, id string, row bson.M) (string, error) {
	saved, err := db.Collection("userReports").UpdateOne(ctx, bson.M{"syncKey": key}, bson.M{"$setOnInsert": row}, options.UpdateOne().SetUpsert(true))
	if mongo.IsDuplicateKeyError(err) || err == nil && saved.UpsertedCount == 0 {
		return "", nil
	}
	if err != nil {
		return "", err
	}
	return id, nil
}
