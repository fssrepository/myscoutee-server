package service

import (
	"context"
	"slices"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	notify "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	groups "github.com/fssrepository/myscoutee-server/go/domain/groups/api"
)

// A nil selection is the job directory. For delivery read only the addressed workspaces.
func NotificationWorkspaces(ctx context.Context, db *mongo.Database, ids []string) (map[string]notify.Workspace, error) {
	filter := bson.M{"groupType": bson.M{"$in": bson.A{"work", "community"}}}
	projection := bson.M{"groupType": 1}
	if ids != nil {
		filter = bson.M{"_id": bson.M{"$in": ids}}
		projection["name"] = 1
	}
	rows, err := store.Find[bson.M](ctx, db.Collection("communityGroups"), filter, options.Find().SetProjection(projection))
	if err != nil {
		return nil, err
	}
	result := map[string]notify.Workspace{}
	for _, id := range groups.BaseIDs {
		if ids == nil || slices.Contains(ids, id) {
			result[id] = notify.Workspace{BaseID: id}
		}
	}
	for _, row := range rows {
		id, ok := row["_id"].(string)
		if !ok {
			continue
		}
		space := result[id]
		space.Name, _ = row["name"].(string)
		if base := groups.BaseID(text(row, "groupType")); base != "" {
			space.BaseID = base
		}
		result[id] = space
	}
	return result, nil
}
