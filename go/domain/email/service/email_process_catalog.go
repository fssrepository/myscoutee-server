package service

import (
	"context"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
)

func EnabledTemplates(ctx context.Context, db *mongo.Database, group *string) ([]bson.M, error) {
	return store.Find[bson.M](ctx, db.Collection("emailTemplates"), bson.M{"baseGroupId": group, "enabled": true}, options.Find().
		SetProjection(bson.M{"_id": 0, "templateKey": 1, "name": 1, "category": 1, "description": 1}).
		SetSort(bson.D{{Key: "templateKey", Value: 1}}))
}

func RecentTaskResults(ctx context.Context, db *mongo.Database, group *string) ([]bson.M, error) {
	rows, err := store.Find[bson.M](ctx, db.Collection("scheduledMessageTasks"), bson.M{"baseGroupId": group, "lastRunAtIso": bson.M{"$ne": nil}}, options.Find().
		SetProjection(bson.M{"_id": 0, "taskKey": 1, "lastRunAtIso": 1, "lastRunStatus": 1, "lastRunDetail": 1, "lastRunCount": 1, "status": 1, "dueAtIso": 1}).
		SetSort(bson.D{{Key: "lastRunAtIso", Value: -1}}).SetLimit(12))
	if err != nil {
		return nil, err
	}
	for i, task := range rows {
		var due any = ""
		if task["status"] == "scheduled" {
			due = task["dueAtIso"]
		}
		rows[i] = bson.M{"taskKey": task["taskKey"], "lastRunAtIso": task["lastRunAtIso"], "status": task["lastRunStatus"],
			"detail": task["lastRunDetail"], "affectedCount": task["lastRunCount"], "nextDueAtIso": due}
	}
	return rows, nil
}
