package measurement

import (
	"context"
	"github.com/fssrepository/myscoutee-server/go/common/measurement"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

func Eligible(ctx context.Context, db *mongo.Database, batch []measurement.Evidence) (map[string]bool, error) {
	ids := make([]string, 0, len(batch))
	for _, e := range batch {
		if e.User != "" && (len(ids) == 0 || ids[len(ids)-1] != e.User) {
			ids = append(ids, e.User)
		}
	}
	eligible := map[string]bool{}
	if len(ids) == 0 {
		return eligible, nil
	}
	cur, err := db.Collection("users").Find(ctx, bson.M{
		"userId": bson.M{"$in": ids}, "networkMeasurementExcluded": bson.M{"$ne": true},
		"status": bson.M{"$nin": bson.A{"D", "B", "I"}}, "profileStatus": bson.M{"$nin": bson.A{"deleted", "blocked", "inactive"}},
		"hostTier":   bson.M{"$not": bson.Regex{Pattern: "^admin$", Options: "i"}},
		"statusText": bson.M{"$not": bson.Regex{Pattern: "^admin workspace$", Options: "i"}},
	}, options.Find().SetProjection(bson.M{"_id": 0, "userId": 1}))
	if err != nil {
		return nil, err
	}
	defer cur.Close(ctx)
	for cur.Next(ctx) {
		if user, ok := cur.Current.Lookup("userId").StringValueOK(); ok {
			eligible[user] = true
		}
	}
	return eligible, cur.Err()
}
