package service

import (
	"cmp"
	"context"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	"math"
	"math/big"
	"regexp"
	"slices"
	"strconv"
	"strings"
	"time"

	groups "github.com/fssrepository/myscoutee-server/go/domain/platform/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

var currencyCode = regexp.MustCompile("^[A-Z]{3}$")

func PaymentSummary(ctx context.Context, db *mongo.Database, owner string, affiliate bool) (bson.M, error) {
	var user bson.M
	err := db.Collection("users").FindOne(ctx, bson.M{"userId": owner}, options.FindOne().SetProjection(bson.M{"summaryCurrency": 1, "workspaceGroupId": 1})).Decode(&user)
	if err != nil && err != mongo.ErrNoDocuments {
		return nil, err
	}
	group, err := groups.JobGroup(ctx, db, user)
	if err != nil {
		return nil, err
	}
	currency, _ := user["summaryCurrency"].(string)
	if !currencyCode.MatchString(currency) {
		currency = "EUR"
	}
	rows, err := observations(ctx, db, group)
	if err != nil {
		return nil, err
	}
	currencies, _ := displayQuotes(rows, time.Now().UTC())
	var fallback any
	for _, row := range rows {
		if row["default"] == true {
			rates, _ := row["rates"].(bson.M)
			if value, ok := rates[currency].(string); ok {
				fallback = value
				break
			}
		}
	}
	match := bson.M{"auditKind": "payment"}
	if affiliate {
		match["affiliateOwnerUserId"] = owner
		match["provider"] = bson.M{"$not": bson.Regex{Pattern: "^\\s*cash\\s*$", Options: "i"}}
		match["status"] = bson.M{"$in": bson.A{"approved", "captured", "partially_refunded", "refunded"}}
	} else {
		match["$or"] = bson.A{bson.M{"userId": owner}, bson.M{"recipientUserId": owner}}
		match["accountedSpentAmount"] = bson.M{"$gt": 0}
	}
	pipeline := bson.A{bson.M{"$match": match}}
	var rate any = 1
	if currency != "EUR" {
		var id any = "$$rateDate"
		if group != nil {
			id = bson.M{"$concat": bson.A{*group + ":", "$$rateDate"}}
		}
		lookup := bson.M{"from": "exchangeRates", "let": bson.M{"rateDate": "$euro.rateDate"}, "as": "observation",
			"pipeline": bson.A{bson.M{"$match": bson.M{"$expr": bson.M{"$eq": bson.A{"$_id", id}}}}}}
		pipeline = append(pipeline, bson.M{"$lookup": lookup})
		input := bson.M{"$ifNull": bson.A{bson.M{"$arrayElemAt": bson.A{"$observation.rates." + currency, 0}}, fallback}}
		rate = bson.M{"$convert": bson.M{"input": input, "to": "decimal", "onError": nil, "onNull": nil}}
	}
	// Round each converted payment before summing, as in PaymentEuroService.
	cents := func(field string) bson.M {
		amount := bson.M{"$toDecimal": bson.M{"$ifNull": bson.A{"$euro." + field, "0"}}}
		product := bson.M{"$multiply": bson.A{amount, 100, bson.M{"$ifNull": bson.A{rate, 0}}}}
		return bson.M{"$round": bson.A{product, 0}}
	}
	available := bson.M{"$and": bson.A{bson.M{"$ne": bson.A{"$euro", nil}}, bson.M{"$ne": bson.A{rate, nil}}}}
	values := bson.M{"gross": cents("amount"), "refund": cents("refunded"), "payer": bson.M{"$eq": bson.A{"$userId", owner}}, "available": available}
	totals := bson.M{"_id": nil, "gross": bson.M{"$sum": "$gross"}, "refunded": bson.M{"$sum": "$refund"},
		"outgoing": bson.M{"$sum": bson.M{"$cond": bson.A{"$payer", "$gross", "$refund"}}},
		"incoming": bson.M{"$sum": bson.M{"$cond": bson.A{"$payer", "$refund", "$gross"}}},
		"missing":  bson.M{"$sum": bson.M{"$cond": bson.A{"$available", 0, 1}}}}
	convert := bson.M{"missing": 1}
	for _, key := range []string{"gross", "refunded", "outgoing", "incoming"} {
		convert[key] = bson.M{"$toLong": "$" + key}
	}
	pipeline = append(pipeline, bson.M{"$project": values}, bson.M{"$group": totals}, bson.M{"$project": convert})
	cur, err := db.Collection("payments").Aggregate(ctx, pipeline)
	if err != nil {
		return nil, err
	}
	defer cur.Close(ctx)
	var t struct{ Gross, Refunded, Outgoing, Incoming, Missing int64 }
	if cur.Next(ctx) {
		if err := cur.Decode(&t); err != nil {
			return nil, err
		}
	}
	return bson.M{"currency": currency, "currencies": currencies, "missingRates": t.Missing,
		"gross": float64(t.Gross) / 100, "refunded": float64(t.Refunded) / 100, "net": float64(t.Gross-t.Refunded) / 100,
		"incoming": float64(t.Incoming) / 100, "outgoing": float64(t.Outgoing) / 100}, cur.Err()
}

func euroSnapshot(ctx context.Context, db *mongo.Database, user bson.M, amount float64, currency string, created time.Time) bson.M {
	group, err := groups.JobGroup(ctx, db, user)
	if err != nil {
		return nil
	}
	rows, err := observations(ctx, db, group)
	if err != nil {
		return nil
	}
	return quoteSnapshot(rows, amount, currency, created)
}

func quoteSnapshot(rows []bson.M, amount float64, currency string, created time.Time) bson.M {
	rate, date, source := paymentRate(rows, created.UTC(), currency)
	snapshot := euroAmount(amount, rate)
	if snapshot == nil {
		return nil
	}
	snapshot["rateDate"], snapshot["source"] = date, source
	return snapshot
}
func applyEuroRefund(euro bson.M, amount float64) {
	if conversion := euroAmount(amount, text(euro, "rate")); conversion != nil {
		euro["refundedMinor"] = conversion["amountMinor"]
		euro["refunded"] = conversion["amount"]
		if conversion["amountMinor"] == int64(0) {
			euro["refunded"] = "0"
		}
	}
}

func euroAmount(amount float64, rate string) bson.M {
	unit, ok := new(big.Rat).SetString(rate)
	if !ok {
		return nil
	}
	digits := 2
	if amount == math.Trunc(amount*10)/10 {
		digits = 1
	}
	gross, _ := new(big.Rat).SetString(strconv.FormatFloat(max(0, amount), 'f', digits, 64))
	gross.Mul(gross, unit)
	if rate != "1" {
		digits += 16
	}
	raw := gross.FloatString(digits)
	if amount <= 0 {
		raw = "0"
	}
	minor, err := strconv.ParseInt(gross.Mul(gross, big.NewRat(100, 1)).FloatString(0), 10, 64)
	if err != nil {
		return nil
	}
	return bson.M{"rate": rate, "amountMinor": minor, "refundedMinor": int64(0), "amount": raw, "refunded": "0"}
}

func SelectCurrency(ctx context.Context, db *mongo.Database, user bson.M, currency string) int {
	group, err := groups.JobGroup(ctx, db, user)
	if err != nil {
		return 503
	}
	codes, _, err := DisplayEuroRates(ctx, db, group)
	if err != nil {
		return 503
	}
	if !slices.Contains(codes, currency) {
		return 400
	}
	_, err = db.Collection("users").UpdateOne(ctx, bson.M{"userId": text(user, "userId")}, bson.M{"$set": bson.M{"summaryCurrency": currency}})
	if err != nil {
		return 503
	}
	return 200
}

// Use one quote history per workspace and guard against concurrent refunds.
func fillMissingEuro(ctx context.Context, outbox jobs.Outbox, group *string, refreshed bool) error {
	db := outbox.DB
	payments := db.Collection("payments")
	filter := bson.D{{Key: "auditKind", Value: "payment"}, {Key: "euro", Value: nil}, {Key: "accountedSpentAmount", Value: bson.M{"$gt": 0}}}
	if !refreshed {
		filter = append(filter, bson.E{Key: "$or", Value: bson.A{bson.M{"euroCheckedAt": nil}, bson.M{"euroCheckedAt": bson.M{"$lt": util.ISO(time.Now().Add(-time.Hour))}}}})
	}
	rows, err := store.OwnerScoped(ctx, payments, filter, bson.D{{Key: "euroCheckedAt", Value: 1}}, 0, 100, func(row bson.M) string { return text(row, "userId") }, func(ctx context.Context, ids []string) (map[string]bool, error) {
		return accounts.MatchingOwners(ctx, db, outbox.Routing, group, ids)
	})
	if err != nil || len(rows) == 0 {
		return err
	}
	quotes, err := observations(ctx, db, group)
	if err != nil {
		return err
	}
	for _, row := range rows {
		fields := bson.M{"euroCheckedAt": util.ISO(time.Now())}
		if euro := missingEuro(row, quotes); euro != nil {
			fields["euro"] = euro
		}
		_, err = payments.UpdateOne(ctx, bson.M{"_id": row["_id"], "version": row["version"], "euro": nil}, bson.M{"$set": fields})
		if err != nil {
			return err
		}
	}
	return nil
}

func missingEuro(row bson.M, quotes []bson.M) bson.M {
	refunded := paymentAmount(row, "refundedAmount")
	switch text(row, "status") {
	case "authorized", "approved", "captured", "partially_refunded", "refunded":
	case "released":
		if refunded <= 0 {
			return nil
		}
	default:
		return nil
	}
	day := paymentTime(cmp.Or(text(row, "capturedAtIso"), text(row, "gatewayApprovedAtIso"), text(row, "createdDate")))
	if day == nil {
		return nil
	}
	amount := paymentAmount(row, "amount")
	snapshot := quoteSnapshot(quotes, amount, strings.ToUpper(text(row, "currency")), *day)
	if snapshot != nil && text(row, "refundedAtIso") != "" {
		applyEuroRefund(snapshot, min(amount, refunded))
	}
	return snapshot
}
