package service

import (
	"context"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"strings"
)

// Resolve both forms of configured administrator in one projected query.
// Parameter-change notifications always exclude the editing administrator.
func OtherAdmins(ctx context.Context, db *mongo.Database, demo bool, configured []string, actor string) ([]string, error) {
	var ids []string
	if demo {
		ids = []string{"admin-demo-ava", "admin-demo-noel"}
	} else {
		configured = util.DistinctIDs(configured)
		if len(configured) == 0 {
			return nil, nil
		}
		emails := make([]string, len(configured))
		for i, key := range configured {
			emails[i] = strings.ToLower(key)
		}
		type profile struct {
			ID     string `bson:"userId"`
			Email  string
			Status string `bson:"profileStatus"`
		}
		rows, err := store.Find[profile](ctx, db.Collection("users"), bson.M{"$or": bson.A{bson.M{"userId": bson.M{"$in": configured}}, bson.M{"email": bson.M{"$in": emails}}}}, options.Find().SetProjection(bson.M{"userId": 1, "email": 1, "profileStatus": 1, "_id": 0}))
		if err != nil {
			return nil, err
		}
		byID, byEmail := map[string]profile{}, map[string]profile{}
		for _, u := range rows {
			byID[u.ID] = u
			if _, exists := byEmail[strings.ToLower(u.Email)]; !exists {
				byEmail[strings.ToLower(u.Email)] = u
			}
		}
		for i, key := range configured {
			u, ok := byID[key]
			if !ok {
				u, ok = byEmail[emails[i]]
			}
			if ok {
				switch strings.ToLower(strings.TrimSpace(u.Status)) {
				case "blocked", "deleted", "inactive":
					continue
				}
				key = u.ID
			}
			ids = append(ids, key)
		}
	}
	filtered := ids[:0]
	for _, id := range ids {
		if id != actor {
			filtered = append(filtered, id)
		}
	}
	return util.DistinctIDs(filtered), nil
}
