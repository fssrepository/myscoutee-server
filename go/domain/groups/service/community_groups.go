package service

import (
	"context"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/controller"
	groupapi "github.com/fssrepository/myscoutee-server/go/domain/groups/api"
)

// A selector entry requires both a group profile and accepted membership.
func Memberships(ctx context.Context, db *mongo.Database, profiles map[accounts.ProfileKey]bool) (map[string][]string, error) {
	groups, err := db.Collection("communityGroups").Find(ctx, bson.M{"_id": bson.M{"$in": groupapi.BaseIDs}, "lifecycleStatus": bson.M{"$ne": "deleted"}, "policy.workspace": true}, options.Find().SetProjection(bson.M{"groupType": 1}))
	if err != nil {
		return nil, err
	}
	defer groups.Close(ctx)
	types := map[string]string{}
	for groups.Next(ctx) {
		var row struct {
			ID   string `bson:"_id"`
			Kind string `bson:"groupType"`
		}
		if err := groups.Decode(&row); err != nil {
			return nil, err
		}
		if row.Kind != "work" && row.Kind != "community" {
			row.Kind = "dating"
		}
		types[row.ID] = row.Kind
	}
	if err := groups.Err(); err != nil {
		return nil, err
	}
	matches, err := db.Collection("activityMembers").Find(ctx, bson.M{"ownerType": "community", "ownerId": bson.M{"$in": groupapi.BaseIDs}, "status": "accepted"}, options.Find().SetProjection(bson.M{"ownerId": 1, "userId": 1}).SetSort(bson.D{{Key: "ownerId", Value: 1}}))
	if err != nil {
		return nil, err
	}
	defer matches.Close(ctx)
	result := map[string][]string{}
	for matches.Next(ctx) {
		var m struct {
			Owner string `bson:"ownerId"`
			User  string `bson:"userId"`
		}
		if err := matches.Decode(&m); err != nil {
			return nil, err
		}
		if kind, ok := types[m.Owner]; ok && profiles[accounts.ProfileKey{Workspace: m.Owner, Account: m.User}] {
			result[m.User] = append(result[m.User], kind)
		}
	}
	return result, matches.Err()
}
