package service

import (
	"context"
	"errors"
	"log/slog"
	"maps"
	"time"

	changes "github.com/fssrepository/myscoutee-base/server/go/common/config/mongo"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/mapper"
	"github.com/fssrepository/myscoutee-server/go/domain/accounts/repository"
	ratings "github.com/fssrepository/myscoutee-server/go/domain/affinity/service"
	campaign "github.com/fssrepository/myscoutee-server/go/domain/campaigns/mapper"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

var buckets = map[string]string{"published": "campaignsPublished", "draft": "campaignsDrafts", "trash": "campaignsTrash"}

func integer(row bson.M, key string) int64 {
	switch n := row[key].(type) {
	case int32:
		return int64(n)
	case int64:
		return n
	}
	return 0
}
func finishChange(ctx context.Context, db *mongo.Database, row bson.M) error {
	change, ok := row["counterChange"].(bson.M)
	if !ok {
		return errors.New("invalid campaign counter change")
	}
	workspace := mapper.Text(change, "workspaceGroupId")
	deltas, _ := change["deltas"].(bson.M)
	revision := integer(change, "revision")
	if err := repository.ApplyMenuChange(ctx, db, mapper.Text(change, "userId"), &workspace, mapper.Text(change, "sourceKey"), revision, deltas); err != nil {
		return err
	}
	_, err := db.Collection(campaigns).UpdateOne(ctx, bson.M{"_id": store.MongoID(campaign.ID(row)), "counterChange.revision": revision}, bson.M{"$unset": bson.M{"counterChange": ""}})
	return err
}
func persist(ctx context.Context, db *mongo.Database, row, old bson.M) int {
	if old["counterChange"] != nil && finishChange(ctx, db, old) != nil {
		return 503
	}
	revision := integer(old, "counterRevision")
	deltas := bson.M{}
	if revision > 0 {
		key, ok := buckets[mapper.Text(old, "status")]
		if !ok {
			return 503
		}
		deltas[key] = int32(-1)
	}
	key, ok := buckets[mapper.Text(row, "status")]
	if !ok {
		return 503
	}
	deltas[key] = int32(integer(deltas, key) + 1)
	id := campaign.ID(row)
	row["counterRevision"] = revision + 1
	row["counterChange"] = bson.M{"userId": row["ownerUserId"], "workspaceGroupId": row["workspaceGroupId"], "sourceKey": "campaign-" + util.ReceiptID(id), "revision": revision + 1, "deltas": deltas}
	row["version"] = int64(0)
	if old["version"] != nil {
		row["version"] = integer(old, "version") + 1
	}
	stored := maps.Clone(row)
	stored["_id"] = store.MongoID(id)
	c := db.Collection(campaigns)
	var err error
	if old == nil {
		_, err = c.InsertOne(ctx, stored)
	} else {
		filter := bson.M{"_id": stored["_id"], "version": old["version"]}
		var result *mongo.UpdateResult
		result, err = c.ReplaceOne(ctx, filter, stored)
		if err == nil && result.MatchedCount != 1 {
			return 409
		}
	}
	if mongo.IsDuplicateKeyError(err) {
		return 409
	}
	if err != nil || finishChange(ctx, db, row) != nil {
		return 503
	}
	delete(row, "counterChange")
	return 200
}
func saveResult(ctx context.Context, db *mongo.Database, viewer, row, old bson.M) (bson.M, int) {
	if status := persist(ctx, db, row, old); status != 200 {
		return nil, status
	}
	filter := bson.M{"userId": row["ownerUserId"], "workspaceGroupId": row["workspaceGroupId"]}
	owner, err := store.One[bson.M](db.Collection("users").FindOne(ctx, filter, options.FindOne().SetProjection(bson.M{"name": 1, "city": 1, "images": bson.M{"$slice": 1}, "locationCoordinates": 1, "menuCounters": 1})))
	if err != nil || owner == nil {
		return nil, 503
	}
	menu, _ := (*owner)["menuCounters"].(bson.M)
	counters := bson.M{}
	for status, key := range buckets {
		counters[status] = accounts.Count(menu[key])
	}
	result := campaign.Item(row, *owner, viewer, ratings.CampaignRating{})
	result["ownCounters"] = counters
	return result, 200
}
func WatchCounters(stream *changes.Changes, db *mongo.Database) {
	stream.Watch(changes.Subscription{Name: "CampaignCounterWork", Collections: []string{campaigns}, Fields: []string{"counterRevision", "counterChange"}, Run: func(ctx context.Context) (time.Time, error) { return RecoverCounters(ctx, db) }})
}
func RecoverCounters(ctx context.Context, db *mongo.Database) (time.Time, error) {
	pending := bson.M{"$or": bson.A{bson.M{"counterChange": bson.M{"$ne": nil}}, bson.M{"counterRevision": bson.M{"$exists": false}}, bson.M{"counterRevision": 0}}}
	c := db.Collection(campaigns)
	rows, err := store.Find[bson.M](ctx, c, pending, options.Find().SetLimit(20))
	if err != nil {
		return time.Time{}, err
	}
	for _, row := range rows {
		failed := false
		if row["counterChange"] != nil {
			failed = finishChange(ctx, db, row) != nil
		} else {
			failed = persist(ctx, db, maps.Clone(row), row) != 200
		}
		if failed {
			slog.Warn("Campaign counter work remains pending", "campaignId", campaign.ID(row))
		}
	}
	if len(rows) == 0 {
		return time.Time{}, nil
	}
	err = c.FindOne(ctx, pending, options.FindOne().SetProjection(bson.M{"_id": 1})).Err()
	if err == mongo.ErrNoDocuments {
		return time.Time{}, nil
	}
	return time.Now().Add(10 * time.Second), err
}
