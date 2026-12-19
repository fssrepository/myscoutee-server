package service

import (
	"context"
	payments "github.com/fssrepository/myscoutee-server/go/domain/payments/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
)

func AccountSummaries(ctx context.Context, db *mongo.Database, owner string) (bson.M, bson.M, error) {
	affiliate, err := payments.AffiliateSummary(ctx, db, owner)
	if err != nil {
		return nil, nil, err
	}
	// Invitations to several events still represent one external participant.
	claimed := bson.M{"$ne": bson.A{bson.M{"$ifNull": bson.A{"$claimedUserId", ""}}, ""}}
	cur, err := db.Collection("integrationParticipantInvites").Aggregate(ctx, bson.A{
		bson.M{"$match": bson.M{"ownerUserId": owner, "reusable": bson.M{"$ne": true}}},
		bson.M{"$group": bson.M{"_id": "$participantId", "registered": bson.M{"$max": bson.M{"$cond": bson.A{claimed, 1, 0}}}}},
		bson.M{"$group": bson.M{"_id": nil, "imported": bson.M{"$sum": 1}, "registered": bson.M{"$sum": "$registered"}}},
	})
	if err != nil {
		return nil, nil, err
	}
	defer cur.Close(ctx)
	var totals struct{ Registered, Imported int64 }
	if cur.Next(ctx) {
		if err := cur.Decode(&totals); err != nil {
			return nil, nil, err
		}
	}
	return affiliate, bson.M{"registered": totals.Registered, "imported": totals.Imported}, cur.Err()
}
