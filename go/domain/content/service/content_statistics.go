package service

import (
	"context"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-server/go/domain/content/repository"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"maps"
)

func feedCounts(ctx context.Context, db *mongo.Database, uid string) (bson.M, error) {
	var u struct {
		Counters bson.M `bson:"feedCounters"`
	}
	err := db.Collection("users").FindOne(ctx, bson.M{"userId": uid}, options.FindOne().SetProjection(bson.M{"feedCounters": 1})).Decode(&u)
	if err == mongo.ErrNoDocuments {
		err = nil
	}
	if u.Counters == nil {
		return bson.M{"revision": int64(0), "counts": bson.M{}}, err
	}
	delete(u.Counters, "_class")
	return u.Counters, err
}
func refreshFeedCounts(ctx context.Context, db *mongo.Database, uid string) (bson.M, int) {
	users := db.Collection("users")
	for range 8 {
		var u struct {
			Counters bson.M `bson:"feedCounters"`
		}
		err := users.FindOne(ctx, bson.M{"userId": uid}, options.FindOne().SetProjection(bson.M{"feedCounters": 1})).Decode(&u)
		if err == mongo.ErrNoDocuments {
			return bson.M{"revision": int64(0), "counts": bson.M{}}, 200
		}
		if err != nil {
			return nil, 503
		}
		c, err := db.Collection(repository.Posts).Aggregate(ctx, bson.A{bson.M{"$match": bson.M{"creatorUserId": uid, "deleted": bson.M{"$ne": true}}}, bson.M{"$group": bson.M{"_id": "$moderationStatus", "n": bson.M{"$sum": 1}}}})
		if err != nil {
			return nil, 503
		}
		var groups []struct {
			Status string `bson:"_id"`
			N      int64
		}
		if c.All(ctx, &groups) != nil {
			return nil, 503
		}
		counts := bson.M{"accepted": int64(0), "under-review": int64(0), "rejected": int64(0), "blocked": int64(0)}
		for _, row := range groups {
			if _, ok := counts[row.Status]; ok {
				counts[row.Status] = row.N
			}
		}
		before, _ := u.Counters["counts"].(bson.M)
		if maps.EqualFunc(before, counts, func(a, b any) bool { return accounts.Count(a) == accounts.Count(b) }) {
			delete(u.Counters, "_class")
			return u.Counters, 200
		}
		filter := bson.M{"userId": uid, "feedCounters": nil}
		if u.Counters != nil {
			delete(filter, "feedCounters")
			filter["feedCounters.revision"] = u.Counters["revision"]
		}
		next := bson.M{"revision": int64(accounts.Count(u.Counters["revision"])) + 1, "counts": counts}
		result, err := users.UpdateOne(ctx, filter, bson.M{"$set": bson.M{"feedCounters": next}})
		if err != nil {
			return nil, 503
		}
		if result.MatchedCount > 0 {
			return next, 200
		}
	}
	return nil, 503
}
func projectFeed(ctx context.Context, db *mongo.Database, item bson.M) (bson.M, int) {
	filter := bson.M{"_id": item["sourceId"], "$or": bson.A{bson.M{"moderationVersion": bson.M{"$lte": item["version"]}}, bson.M{"moderationVersion": bson.M{"$exists": false}}}}
	values := bson.M{"moderationVersion": item["version"], "moderationStatus": item["status"], "deleted": item["deleted"] == true}
	if _, err := db.Collection(repository.Posts).UpdateOne(ctx, filter, bson.M{"$set": values}); err != nil {
		return nil, 503
	}
	uid, _ := item["ownerUserId"].(string)
	return refreshFeedCounts(ctx, db, uid)
}
