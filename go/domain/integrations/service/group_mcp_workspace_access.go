package service

import (
	"context"
	"errors"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

func MCPWorkspace(ctx context.Context, db *mongo.Database, owner, account, group string) (string, int) {
	var row struct {
		Name            string
		LifecycleStatus string `bson:"lifecycleStatus"`
		Policy          struct{ Workspace bool }
	}
	err := db.Collection("communityGroups").FindOne(ctx, bson.M{"_id": store.MongoID(group)}, options.FindOne().SetProjection(bson.M{"name": 1, "lifecycleStatus": 1, "policy.workspace": 1})).Decode(&row)
	if errors.Is(err, mongo.ErrNoDocuments) {
		return "", 404
	}
	if err != nil {
		return "", 500
	}
	if row.LifecycleStatus == "deleted" || !row.Policy.Workspace {
		return "", 403
	}
	err = db.Collection("activityMembers").FindOne(ctx, bson.M{"ownerType": "community", "ownerId": group, "userId": account, "status": "accepted"}, options.FindOne().SetProjection(bson.M{"_id": 1})).Err()
	if errors.Is(err, mongo.ErrNoDocuments) {
		return "", 403
	}
	if err != nil {
		return "", 500
	}
	var profile struct {
		ID string `bson:"userId"`
	}
	err = db.Collection("users").FindOne(ctx, bson.M{"workspaceGroupId": group, "accountUserId": account}, options.FindOne().SetProjection(bson.M{"userId": 1})).Decode(&profile)
	if errors.Is(err, mongo.ErrNoDocuments) {
		return "", 409
	}
	if err != nil {
		return "", 500
	}
	if profile.ID != owner {
		return "", 400
	}
	return row.Name, 200
}
