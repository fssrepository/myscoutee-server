package service

import (
	"context"
	"slices"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	groups "github.com/fssrepository/myscoutee-server/go/domain/groups/api"
	directory "github.com/fssrepository/myscoutee-server/go/domain/groups/service"
)

func JobGroup(ctx context.Context, db *mongo.Database, user bson.M) (*string, error) {
	workspace, _ := user["workspaceGroupId"].(string)
	if workspace == "" {
		return nil, nil
	}
	if slices.Contains(groups.BaseIDs, workspace) {
		return &workspace, nil
	}
	spaces, err := directory.NotificationWorkspaces(ctx, db, []string{workspace})
	if err != nil {
		return nil, err
	}
	if id := spaces[workspace].BaseID; id != "" {
		return &id, nil
	}
	return nil, nil
}

func WorkspaceBaseIDs(ctx context.Context, db *mongo.Database) (map[string]string, error) {
	spaces, err := directory.NotificationWorkspaces(ctx, db, nil)
	if err != nil {
		return nil, err
	}
	result := map[string]string{}
	for id, space := range spaces {
		if space.BaseID != "" {
			result[id] = space.BaseID
		}
	}
	return result, nil
}

func EventJobGroup(ctx context.Context, db *mongo.Database, id string) (*string, error) {
	return ownedJobGroup(ctx, db, "events", bson.M{"sourceId": id})
}

func AssetJobGroup(ctx context.Context, db *mongo.Database, id string) (*string, error) {
	return ownedJobGroup(ctx, db, "assets", bson.M{"assetId": id})
}

func ownedJobGroup(ctx context.Context, db *mongo.Database, collection string, filter bson.M) (*string, error) {
	var record bson.M
	err := db.Collection(collection).FindOne(ctx, filter, options.FindOne().SetProjection(bson.M{"workspaceGroupId": 1, "ownerUserId": 1, "creatorUserId": 1})).Decode(&record)
	if err == mongo.ErrNoDocuments {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	if record["workspaceGroupId"] != nil {
		return JobGroup(ctx, db, record)
	}
	owner := record["ownerUserId"]
	if owner == nil {
		owner = record["creatorUserId"]
	}
	if owner == nil {
		return nil, nil
	}
	var user bson.M
	err = db.Collection("users").FindOne(ctx, bson.M{"userId": owner}, options.FindOne().SetProjection(bson.M{"workspaceGroupId": 1})).Decode(&user)
	if err == mongo.ErrNoDocuments {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	return JobGroup(ctx, db, user)
}
