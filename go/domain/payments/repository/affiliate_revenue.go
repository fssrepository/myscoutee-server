package repository

import (
	"context"
	"errors"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"maps"
)

func ledgerNumber(row bson.M, key string) int64 {
	switch n := row[key].(type) {
	case int32:
		return int64(n)
	case int64:
		return n
	case float64:
		return int64(n)
	}
	return 0
}

func completeContribution(ctx context.Context, db *mongo.Database, owner string, op bson.M) error {
	next, ok := op["next"].(bson.M)
	delta, _ := op["delta"].(bson.M)
	if !ok || delta == nil || op["id"] == nil {
		return errors.New("invalid pending contribution")
	}
	// A delayed helper cannot replace a newer contribution or apply this delta twice.
	cond := bson.M{"$lte": bson.A{bson.M{"$ifNull": bson.A{"$version", int64(-1)}}, ledgerNumber(next, "version")}}
	pipeline := mongo.Pipeline{bson.D{{Key: "$replaceWith", Value: bson.M{"$cond": bson.A{cond, bson.M{"$literal": next}, "$$ROOT"}}}}}
	if _, err := db.Collection("affiliatePaymentContributions").UpdateOne(ctx, bson.M{"_id": next["_id"]}, pipeline, options.UpdateOne().SetUpsert(true)); err != nil {
		return err
	}
	increment := maps.Clone(delta)
	increment["revision"] = int64(1)
	_, err := db.Collection("affiliatePartners").UpdateOne(ctx, bson.M{"_id": owner, "pending.id": op["id"]}, bson.M{"$inc": increment, "$unset": bson.M{"pending": ""}})
	return err
}
func RecordContribution(ctx context.Context, db *mongo.Database, owner, paymentID string, version int64, currency string, gross, refunded, bookings int64) error {
	partners := db.Collection("affiliatePartners")
	pk := bson.M{"_id": owner}
	if _, err := partners.UpdateOne(ctx, pk, bson.M{"$setOnInsert": bson.M{"revision": int64(0)}}, options.UpdateOne().SetUpsert(true)); err != nil {
		return err
	}
	id := owner + ":" + paymentID
	for range 20 {
		var partner, prev bson.M
		if err := partners.FindOne(ctx, pk).Decode(&partner); err != nil {
			return err
		}
		if pending, ok := partner["pending"].(bson.M); ok {
			if err := completeContribution(ctx, db, owner, pending); err != nil {
				return err
			}
			continue
		}
		err := db.Collection("affiliatePaymentContributions").FindOne(ctx, bson.M{"_id": id}).Decode(&prev)
		if err != nil && err != mongo.ErrNoDocuments {
			return err
		}
		if prev != nil && ledgerNumber(prev, "version") >= version {
			var latest bson.M
			if err := partners.FindOne(ctx, pk).Decode(&latest); err != nil {
				return err
			}
			if pending, ok := latest["pending"].(bson.M); ok {
				if err := completeContribution(ctx, db, owner, pending); err != nil {
					return err
				}
				continue
			}
			return nil
		}
		if prev != nil && prev["currency"] != currency {
			return errors.New("affiliate payment currency changed")
		}
		purchases := int64(0)
		if gross > 0 {
			purchases = 1
		}
		next := bson.M{"_id": id, "ownerUserId": owner, "version": version, "currency": currency, "gross": gross, "refunded": refunded, "bookings": bookings, "purchases": purchases}
		g, r := gross-ledgerNumber(prev, "gross"), refunded-ledgerNumber(prev, "refunded")
		base := "totals." + currency + "."
		delta := bson.M{base + "grossMinor": g, base + "refundedMinor": r, base + "netMinor": g - r, "eventBookings": bookings - ledgerNumber(prev, "bookings"), "purchases": purchases - ledgerNumber(prev, "purchases")}
		op := bson.M{"id": util.UUID(), "next": next, "delta": delta}
		result, err := partners.UpdateOne(ctx, bson.M{"_id": owner, "revision": ledgerNumber(partner, "revision"), "pending": nil}, bson.M{"$set": bson.M{"pending": op}})
		if err != nil {
			return err
		}
		if result.ModifiedCount == 1 {
			return completeContribution(ctx, db, owner, op)
		}
	}
	return errors.New("affiliate payment still pending")
}
