package api

import (
	"context"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
)

func WorkspaceCriteria(ctx context.Context, db *mongo.Database, group *string, directory jobs.Routing) (bson.M, error) {
	spaces, err := directory.Workspaces(ctx, db, nil)
	if err != nil {
		return nil, err
	}
	ids := []string{}
	for id, owner := range spaces {
		if owner.BaseID != "" && (group == nil || *group == owner.BaseID) {
			ids = append(ids, id)
		}
	}
	op := "$in"
	if group == nil {
		op = "$nin"
	}
	return bson.M{op: ids}, nil
}
