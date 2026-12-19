package service

import (
	"context"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

func AffiliateCode(ctx context.Context, db *mongo.Database, owner string) (string, error) {
	var link struct{ Code string }
	err := db.Collection("affiliateLinks").FindOneAndUpdate(ctx, bson.M{"_id": store.MongoID(owner)},
		bson.M{"$setOnInsert": bson.M{"code": util.UUID(), "createdAtIso": util.ISO(time.Now())}},
		options.FindOneAndUpdate().SetUpsert(true).SetReturnDocument(options.After)).Decode(&link)
	return link.Code, err
}

func AffiliateSummary(ctx context.Context, db *mongo.Database, owner string) (bson.M, error) {
	code, err := AffiliateCode(ctx, db, owner)
	if err != nil {
		return nil, err
	}
	registered, err := db.Collection("affiliateRegistrations").CountDocuments(ctx, bson.M{"referrerUserId": owner})
	if err != nil {
		return nil, err
	}
	var partner struct {
		Totals map[string]struct {
			Gross    int64 `bson:"grossMinor"`
			Refunded int64 `bson:"refundedMinor"`
			Net      int64 `bson:"netMinor"`
		}
		Purchases int64
		Bookings  int64 `bson:"eventBookings"`
	}
	err = db.Collection("affiliatePartners").FindOne(ctx, bson.M{"_id": owner}, options.FindOne().SetProjection(bson.M{"totals": 1, "purchases": 1, "eventBookings": 1})).Decode(&partner)
	if err != nil && err != mongo.ErrNoDocuments {
		return nil, err
	}
	currencies := bson.M{}
	for k, v := range partner.Totals {
		currencies[k] = bson.M{"gross": float64(v.Gross) / 100, "refunded": float64(v.Refunded) / 100, "net": float64(v.Net) / 100}
	}
	euro, err := PaymentSummary(ctx, db, owner, true)
	if err != nil {
		return nil, err
	}
	return bson.M{"url": "/entry?affiliate=" + code, "registered": registered, "revenue": bson.M{"currencies": currencies, "purchases": partner.Purchases, "eventBookings": partner.Bookings, "euroSummary": euro}}, nil
}
