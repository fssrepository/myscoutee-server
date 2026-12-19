package service

import (
	"cmp"
	"context"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

type ratingExclusions struct{ people, pairs []string }

func backfillHomeRatings(ctx context.Context, db *mongo.Database) error {
	profiles, err := store.Find[bson.M](ctx, db.Collection("users"), bson.M{"homeGameRateProjectionVersion": bson.M{"$ne": 1}}, options.Find().SetProjection(bson.M{"userId": 1}))
	if err != nil {
		return err
	}
	var ids []string
	for _, u := range profiles {
		ids = append(ids, field(u, "userId"))
	}
	return refreshHomeRatings(ctx, db, ids, nil)
}
func refreshHomeRatings(ctx context.Context, db *mongo.Database, owners []string, changed []bson.M) error {
	owners = util.DistinctIDs(owners)
	if len(owners) == 0 {
		return nil
	}
	rows, err := store.Find[bson.M](ctx, db.Collection("userRates"), bson.M{"ownerUserId": bson.M{"$in": owners}}, options.Find().SetProjection(bson.M{"ownerUserId": 1, "mode": 1, "relatedUserId": 1, "secondaryRelatedUserId": 1, "scoreGiven": 1, "met": 1, "updatedDate": 1, "createdDate": 1}))
	if err != nil {
		return err
	}
	grouped := map[string]ratingExclusions{}
	for _, r := range rows {
		if r["met"] != true && number(r["scoreGiven"], 0) < 1 {
			continue
		}
		k := naturalKey(r)
		group := grouped[k.owner]
		for _, id := range []string{k.first, k.second} {
			if id != "" && id != k.owner {
				group.people = append(group.people, id)
			}
		}
		if k.mode == "pair" {
			if p := ratingPair(r); p.left != "" {
				group.pairs = append(group.pairs, p.left+":"+p.right)
			}
		}
		grouped[k.owner] = group
	}
	latest := map[string]int64{}
	backfill := changed == nil
	if backfill {
		changed = rows
	}
	for _, r := range changed {
		ms := rateMillis(cmp.Or(field(r, "updatedDate"), field(r, "createdDate")), 0, false)
		if ms > 0 {
			for _, id := range rateParticipants([]bson.M{r}) {
				latest[id] = max(latest[id], ms)
			}
		}
	}
	now := util.ISO(time.Now())
	var writes []mongo.WriteModel
	write := func(id string, update bson.M) {
		if ms := latest[id]; ms > 0 {
			update["$max"] = bson.M{"homeGameLastRateActivityMs": ms}
			delete(latest, id)
		}
		writes = append(writes, mongo.NewUpdateOneModel().SetFilter(bson.M{"userId": id}).SetUpdate(update))
	}
	for _, id := range owners {
		group := grouped[id]
		write(id, bson.M{"$set": bson.M{"homeGameRatedUserIds": util.DistinctIDs(group.people), "homeGameRatedPairKeys": util.DistinctIDs(group.pairs), "homeGameRateProjectionVersion": 1, "homeGameRateProjectionUpdatedAtIso": now}})
	}
	if !backfill {
		for id := range latest {
			write(id, bson.M{})
		}
	}
	_, err = db.Collection("users").BulkWrite(ctx, writes, options.BulkWrite().SetOrdered(false))
	return err
}
