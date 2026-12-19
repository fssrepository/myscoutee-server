package service

import (
	"context"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-server/go/domain/accounts/repository"
	groups "github.com/fssrepository/myscoutee-server/go/domain/groups/api"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

func Actor(ctx context.Context, db *mongo.Database, profile bson.M) (string, int) {
	actor := text(profile, "accountUserId")
	if actor == "" {
		actor = text(profile, "userId")
	}
	if actor == "" {
		return "", 401
	}
	_, _, _, status := repository.Workspace(ctx, db, actor, groups.BaseIDs[1])
	return actor, status
}

func adminFilter(actor string) bson.M {
	return bson.M{"ownerType": "community", "userId": actor, "status": "accepted", "role": "Admin"}
}
func isAdmin(ctx context.Context, db *mongo.Database, group, actor string) (bool, error) {
	if group == "" {
		return false, nil
	}
	filter := adminFilter(actor)
	filter["ownerId"] = group
	err := db.Collection("activityMembers").FindOne(ctx, filter, options.FindOne().SetProjection(bson.M{"_id": 1})).Err()
	if err == mongo.ErrNoDocuments {
		return false, nil
	}
	return err == nil, err
}
func memberGroups(ctx context.Context, db *mongo.Database, actor string, adminOnly bool) ([]string, error) {
	scope := adminFilter(actor)
	if !adminOnly {
		delete(scope, "role")
	}
	members, err := store.Find[bson.M](ctx, db.Collection("activityMembers"), scope, options.Find().SetProjection(bson.M{"ownerId": 1}))
	ids := []store.MongoID{}
	for _, member := range members {
		ids = append(ids, store.MongoID(text(member, "ownerId")))
	}
	out := []string{}
	if err != nil || len(ids) == 0 {
		return out, err
	}
	filter := bson.M{"_id": bson.M{"$in": ids, "$nin": groups.BaseIDs}, "groupType": "community", "lifecycleStatus": bson.M{"$nin": bson.A{"deleted", "under-review"}}}
	rows, err := store.Find[bson.M](ctx, db.Collection("communityGroups"), filter, options.Find().SetProjection(bson.M{"_id": 1}))
	for _, row := range rows {
		out = append(out, documentID(row))
	}
	return out, err
}
func documentID(row bson.M) string {
	if id, ok := row["_id"].(bson.ObjectID); ok {
		return id.Hex()
	}
	if id := text(row, "_id"); id != "" {
		return id
	}
	return text(row, "id")
}

func (a audience) member(actor string) bool {
	for _, m := range a.accepted {
		if text(m, "userId") == actor {
			return true
		}
	}
	return false
}
func (a audience) selectAudience(all bool, selected []string) (bson.A, bool) {
	allowed := make(map[string]bool, len(a.accepted))
	out := bson.A{}
	for _, m := range a.accepted {
		id := text(m, "userId")
		if all && !allowed[id] {
			out = append(out, id)
		}
		allowed[id] = true
	}
	if all {
		return out, true
	}
	if selected == nil || len(selected) > 10000 {
		return nil, false
	}
	for _, id := range selected {
		available, known := allowed[id]
		if !known {
			return nil, false
		}
		if available {
			out = append(out, id)
			allowed[id] = false
		}
	}
	return out, true
}
