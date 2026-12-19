package revenue

import (
	"context"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"strings"
)

type Payment struct {
	Status         string  `bson:"status"`
	Provider       string  `bson:"provider"`
	Checkout       string  `bson:"checkoutSessionId"`
	Gateway        string  `bson:"gatewaySessionId"`
	Date           string  `bson:"createdDate"`
	User           string  `bson:"userId"`
	Source         string  `bson:"sourceId"`
	Amount         float64 `bson:"amount"`
	Currency       string  `bson:"currency"`
	Refund         float64 `bson:"refundedAmount"`
	RefundCurrency string  `bson:"refundCurrency"`
}

// Stream only finalized, original payments. Daily reports do not need buyer IDs.
func Candidates(ctx context.Context, db *mongo.Database, daily bool, consume func(Payment)) error {
	filter := bson.M{"status": bson.M{"$in": bson.A{"approved", "partially_refunded", "refunded"}}, "provider": bson.M{"$ne": "dummy"}, "auditKind": bson.M{"$in": bson.A{nil, "", "payment"}}}
	fields := bson.M{"_id": 0, "status": 1, "provider": 1, "checkoutSessionId": 1, "gatewaySessionId": 1, "createdDate": 1, "amount": 1, "currency": 1, "refundedAmount": 1, "refundCurrency": 1}
	if !daily {
		fields["sourceId"], fields["userId"] = 1, 1
	}
	cur, err := db.Collection("payments").Find(ctx, filter, options.Find().SetProjection(fields))
	if err != nil {
		return err
	}
	defer cur.Close(ctx)
	dummy := func(id string) bool { return strings.HasPrefix(strings.ToLower(strings.TrimSpace(id)), "dummy_") }
	for cur.Next(ctx) {
		var row Payment
		if err := cur.Decode(&row); err != nil {
			return err
		}
		if strings.EqualFold(strings.TrimSpace(row.Provider), "dummy") || dummy(row.Gateway) || dummy(row.Checkout) {
			continue
		}
		consume(row)
	}
	return cur.Err()
}
