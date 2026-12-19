package repository

import (
	"context"
	"maps"
	"slices"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-server/go/domain/accounts/mapper"
)

func Admit(ctx context.Context, db *mongo.Database, group, account bson.M) error {
	policy, _ := group["policy"].(bson.M)
	if policy["workspace"] != true {
		return nil
	}
	id := group["_id"].(string)
	identity := bson.M{"workspaceGroupId": id, "accountUserId": account["userId"]}
	_, err := db.Collection("users").UpdateOne(ctx, identity, bson.M{"$setOnInsert": mapper.WorkspaceProfile(account, id)}, options.UpdateOne().SetUpsert(true))
	return err
}

func ApplyPolicy(ctx context.Context, db *mongo.Database, id string, enabled bool, required []string) error {
	users := db.Collection("users")
	accepted, err := store.Find[bson.M](ctx, db.Collection("activityMembers"), bson.M{"ownerType": "community", "ownerId": id, "status": "accepted"}, options.Find().SetProjection(bson.M{"userId": 1}))
	if err != nil {
		return err
	}
	missing := map[string]bool{}
	for _, member := range accepted {
		if uid, ok := member["userId"].(string); ok {
			missing[uid] = true
		}
	}
	existing, err := store.Find[bson.M](ctx, users, bson.M{"workspaceGroupId": id}, options.Find().SetProjection(bson.M{"accountUserId": 1}))
	if err != nil {
		return err
	}
	for _, u := range existing {
		account, _ := u["accountUserId"].(string)
		delete(missing, account)
	}
	if len(missing) > 0 {
		rows, err := store.Find[bson.M](ctx, users, bson.M{"userId": bson.M{"$in": slices.Collect(maps.Keys(missing))}})
		if err != nil {
			return err
		}
		writes := []mongo.WriteModel{}
		for _, u := range rows {
			writes = append(writes, mongo.NewUpdateOneModel().SetFilter(bson.M{"workspaceGroupId": id, "accountUserId": u["userId"]}).SetUpdate(bson.M{"$setOnInsert": mapper.WorkspaceProfile(u, id)}).SetUpsert(true))
		}
		if len(writes) > 0 {
			if _, err := users.BulkWrite(ctx, writes); err != nil {
				return err
			}
		}
	}
	if enabled && len(required) > 0 {
		_, err = users.UpdateMany(ctx, bson.M{"workspaceGroupId": id, "profileDetails.0": bson.M{"$exists": true}}, bson.M{"$set": bson.M{"profileDetails.$[].rows.$[required].privacy": "Public"}}, options.UpdateMany().SetArrayFilters([]any{bson.M{"required.labelKey": bson.M{"$in": required}}}))
	}
	return err
}

func Workspace(ctx context.Context, db *mongo.Database, account, id string) (bson.M, bson.M, bson.M, int) {
	group, err := store.One[bson.M](db.Collection("communityGroups").FindOne(ctx, bson.M{"_id": id}))
	if err != nil {
		return nil, nil, nil, 503
	}
	if group == nil {
		return nil, nil, nil, 404
	}
	policy, _ := (*group)["policy"].(bson.M)
	if (*group)["lifecycleStatus"] == "deleted" || policy["workspace"] != true {
		return nil, nil, nil, 403
	}
	member, err := store.One[bson.M](db.Collection("activityMembers").FindOne(ctx, bson.M{"ownerType": "community", "ownerId": id, "userId": account, "status": "accepted"}))
	if err != nil {
		return nil, nil, nil, 503
	}
	if member == nil {
		return nil, nil, nil, 403
	}
	selected, err := store.One[bson.M](db.Collection("users").FindOne(ctx, bson.M{"workspaceGroupId": id, "accountUserId": account}))
	if err != nil {
		return nil, nil, nil, 503
	}
	if selected == nil {
		return nil, nil, nil, 409
	}
	return *group, *member, *selected, 0
}

func Activate(ctx context.Context, db *mongo.Database, uid string, id any) error {
	_, err := db.Collection("users").UpdateOne(ctx, bson.M{"userId": uid, "workspaceGroupId": nil}, bson.M{"$set": bson.M{"activeWorkspaceGroupId": id}})
	return err
}
