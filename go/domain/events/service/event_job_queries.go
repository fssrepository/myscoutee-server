package service

import (
	"context"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	platform "github.com/fssrepository/myscoutee-server/go/domain/platform/api"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
)

// Apply the event owner's workspace before any job-specific sorting or limits.
func eventOwned(ctx context.Context, db *mongo.Database, group *string, directory jobs.Routing, field string) (bson.A, error) {
	scope, err := eventWorkspaceCriteria(ctx, db, group, directory)
	if err != nil {
		return nil, err
	}
	return eventOwnerFilter(field, scope), nil
}

func eventOwnerFilter(field string, scope bson.M) bson.A {
	return bson.A{
		bson.M{"$lookup": bson.M{"from": "events", "localField": field, "foreignField": "sourceId", "as": "__jobOwner", "pipeline": bson.A{bson.M{"$project": bson.M{"workspaceGroupId": 1, "_id": 0}}}}},
		bson.M{"$match": bson.M{"__jobOwner.0": bson.M{"$exists": true}, "__jobOwner.workspaceGroupId": scope}},
		bson.M{"$unset": "__jobOwner"},
	}
}

func eventWorkspaceCriteria(ctx context.Context, db *mongo.Database, group *string, directory jobs.Routing) (bson.M, error) {
	return platform.WorkspaceCriteria(ctx, db, group, directory)
}
