package api

import (
	"context"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

func ScoresGiven(ctx context.Context, db *mongo.Database, profile string, owners []string) (map[string]float64, error) {
	result := map[string]float64{}
	if len(owners) == 0 {
		return result, nil
	}
	filter := bson.M{"ownerUserId": profile, "relatedUserId": bson.M{"$in": owners}, "campaignId": nil, "scoreGiven": bson.M{"$ne": nil}}
	type given struct {
		ID    string  `bson:"relatedUserId"`
		Score float64 `bson:"scoreGiven"`
	}
	rates, err := store.Find[given](ctx, db.Collection("userRates"), filter, options.Find().SetProjection(bson.M{"relatedUserId": 1, "scoreGiven": 1}))
	for _, rate := range rates {
		result[rate.ID] = rate.Score
	}
	return result, err
}

type SingleMeeting struct {
	Owner     string  `bson:"ownerUserId"`
	Related   string  `bson:"relatedUserId"`
	Created   string  `bson:"createdDate"`
	Updated   string  `bson:"updatedDate"`
	EventName string  `bson:"eventName"`
	Affinity  float64 `bson:"affinityScore"`
}

func SingleMeetings(ctx context.Context, db *mongo.Database, uid string) ([]SingleMeeting, error) {
	filter := bson.M{"aggregated": bson.M{"$ne": true}, "mode": "single", "met": true, "$or": bson.A{bson.M{"ownerUserId": uid}, bson.M{"relatedUserId": uid}}}
	return store.Find[SingleMeeting](ctx, db.Collection("userRates"), filter, options.Find().SetProjection(bson.M{"ownerUserId": 1, "relatedUserId": 1, "createdDate": 1, "updatedDate": 1, "eventName": 1, "affinityScore": 1}))
}
