package service

import (
	"context"
	"slices"
	"strings"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
)

func ReportEvent(ctx context.Context, db *mongo.Database, id string) (bson.M, error) {
	rows, err := store.Find[bson.M](ctx, db.Collection("events"), bson.M{"sourceId": id}, options.Find().SetProjection(bson.M{"ownerUserId": 1, "creatorUserId": 1, "admins": 1, "title": 1, "startAtIso": 1, "status": 1, "acceptedMembers": 1}))
	if err != nil {
		return nil, err
	}
	var best bson.M
	for _, row := range rows {
		active, current := row["status"] == "A", best["status"] == "A"
		if best == nil || active && !current || active == current && accounts.Count(row["acceptedMembers"]) >= accounts.Count(best["acceptedMembers"]) {
			best = row
		}
	}
	return best, nil
}

func ReportOrganizer(row bson.M, target string) bool {
	if row["status"] != "A" || target == "" {
		return false
	}
	for _, key := range []string{"ownerUserId", "creatorUserId"} {
		if id, _ := row[key].(string); strings.TrimSpace(id) == target {
			return true
		}
	}
	return slices.Contains(accounts.ProfileStrings(row["admins"]), target)
}

func ReportMembers(ctx context.Context, db *mongo.Database, eventID, actor, target string) (map[string]string, error) {
	rows, err := store.Find[bson.M](ctx, db.Collection("activityMembers"), bson.M{"ownerType": "event", "ownerId": eventID, "userId": bson.M{"$in": bson.A{actor, target}}}, options.Find().SetProjection(bson.M{"userId": 1, "syncKey": 1, "status": 1}))
	if err != nil {
		return nil, err
	}
	result := map[string]string{}
	for _, row := range rows {
		status, _ := row["status"].(string)
		if strings.TrimSpace(status) != "accepted" {
			continue
		}
		user, _ := row["userId"].(string)
		key, _ := row["syncKey"].(string)
		id, _ := row["_id"].(string)
		if oid, ok := row["_id"].(bson.ObjectID); ok {
			id = oid.Hex()
		}
		result[user] = util.FirstNonBlank(key, id)
	}
	return result, nil
}
