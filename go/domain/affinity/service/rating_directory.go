package service

import (
	"context"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

func HasPositiveCampaignRating(ctx context.Context, db *mongo.Database, id, viewer, organizer string) (bool, error) {
	n, err := db.Collection("userRates").CountDocuments(ctx, bson.M{"campaignId": id, "ownerUserId": viewer, "relatedUserId": organizer, "scoreGiven": bson.M{"$gt": 0}}, options.Count().SetLimit(1))
	return n > 0, err
}
