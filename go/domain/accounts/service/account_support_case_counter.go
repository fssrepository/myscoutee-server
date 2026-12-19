package service

import (
	"context"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/mapper"
	chat "github.com/fssrepository/myscoutee-base/server/go/domain/chat/service"
)

func RefreshSupportCounters(ctx context.Context, db *mongo.Database) error {
	users := db.Collection("users")
	cursor, err := users.Find(ctx, bson.M{"$or": bson.A{bson.M{"hostTier": "Admin"}, bson.M{"userId": bson.M{"$in": bson.A{"admin-demo-ava", "admin-demo-noel"}}}}}, options.Find().SetProjection(bson.M{"userId": 1, "workspaceGroupId": 1}))
	if err != nil {
		return err
	}
	defer cursor.Close(ctx)
	byBase := map[string][]string{}
	for cursor.Next(ctx) {
		var row bson.M
		if err := cursor.Decode(&row); err != nil {
			return err
		}
		if user := mapper.Text(row, "userId"); user != "" {
			base := mapper.Text(row, "workspaceGroupId")
			byBase[base] = append(byBase[base], user)
		}
	}
	if err := cursor.Err(); err != nil {
		return err
	}
	for base, ids := range byBase {
		counts, err := (chat.Directory{DB: db}).SupportCaseCounts(ctx, base)
		if err != nil {
			return err
		}
		fields := bson.M{}
		var total int32
		for _, state := range []string{"pending", "warned", "picked", "solved", "blocked"} {
			fields["activities.chat.supportCases."+state] = counts[state]
			total += counts[state]
		}
		fields["activities.chat.supportCases.all"] = total
		if _, err = users.UpdateMany(ctx, bson.M{"userId": bson.M{"$in": ids}}, bson.M{"$set": fields}); err != nil {
			return err
		}
	}
	return nil
}
