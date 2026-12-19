package service

import (
	"context"
	"maps"
	"slices"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
)

func PurgeRatings(ctx context.Context, db *mongo.Database, user string) error {
	fields := []string{"ownerUserId", "relatedUserId", "secondaryRelatedUserId", "bridgeUserId", "createdUser", "updatedUser"}
	clauses := bson.A{}
	for _, name := range fields {
		clauses = append(clauses, bson.M{name: user})
	}
	pairs, err := store.Find[bson.M](ctx, db.Collection("userRates"), bson.M{"mode": "pair", "$or": clauses}, options.Find().SetProjection(bson.M{"relatedUserId": 1, "secondaryRelatedUserId": 1}))
	if err != nil {
		return err
	}
	affected := map[string]bool{}
	for _, pair := range pairs {
		a, b := field(pair, "relatedUserId"), field(pair, "secondaryRelatedUserId")
		if user != a && user != b && a != "" && b != "" {
			affected[a], affected[b] = true, true
		}
	}
	if err = store.DeleteByAnyField(ctx, db, "userRates", user, fields...); err != nil {
		return err
	}
	if len(affected) == 0 {
		return nil
	}
	return RebuildPairRatings(ctx, db, slices.Collect(maps.Keys(affected)))
}
