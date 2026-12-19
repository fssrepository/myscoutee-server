package service

import (
	"context"
	"maps"
	"math/big"
	"slices"
	"time"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
)

func DisplayEuroRates(ctx context.Context, db *mongo.Database, group *string) ([]string, map[string]float64, error) {
	observations, err := observations(ctx, db, group)
	if err != nil {
		return nil, nil, err
	}
	codes, selected := displayQuotes(observations, time.Now().UTC())
	rates := map[string]float64{"EUR": 1}
	for code, rate := range selected {
		rounded, ok := new(big.Rat).SetString(eurosPerUnit(rate))
		if !ok {
			continue
		}
		rates[code], _ = rounded.Float64()
	}
	return codes, rates, nil
}

func displayQuotes(observations []bson.M, today time.Time) ([]string, map[string]string) {
	codes := map[string]bool{"EUR": true}
	selected := map[string]string{}
	var fallback bson.M
	start, end := today.AddDate(0, 0, -7).Format(time.DateOnly), today.Format(time.DateOnly)
	add := func(values bson.M) {
		for code, raw := range values {
			if rate, ok := raw.(string); ok && selected[code] == "" {
				selected[code] = rate
			}
		}
	}
	for _, row := range observations {
		values, _ := row["rates"].(bson.M)
		for code := range values {
			codes[code] = true
		}
		if row["default"] == true {
			fallback = values
			continue
		}
		date, ok := row["date"].(string)
		if !ok {
			date, _ = row["_id"].(string)
		}
		if date >= start && date <= end {
			add(values)
			selected["EUR"] = "1"
		}
	}
	add(fallback)
	return slices.Sorted(maps.Keys(codes)), selected
}

func observations(ctx context.Context, db *mongo.Database, group *string) ([]bson.M, error) {
	return store.Find[bson.M](ctx, db.Collection("exchangeRates"), bson.M{"baseGroupId": group}, options.Find().SetSort(bson.D{{Key: "_id", Value: -1}}).SetLimit(400))
}

func paymentRate(rows []bson.M, day time.Time, currency string) (string, string, string) {
	var fallback bson.M
	start, end := day.AddDate(0, 0, -7).Format(time.DateOnly), day.Format(time.DateOnly)
	for _, row := range rows {
		if row["default"] == true {
			fallback = row
			continue
		}
		date := text(row, "date")
		if date == "" {
			date = text(row, "_id")
		}
		if date < start || date > end {
			continue
		}
		if currency == "EUR" {
			return "1", date, text(row, "source")
		}
		rates, _ := row["rates"].(bson.M)
		if rate := text(rates, currency); rate != "" {
			return eurosPerUnit(rate), date, text(row, "source")
		}
	}
	rates, _ := fallback["rates"].(bson.M)
	if rate := text(rates, currency); rate != "" {
		date := text(fallback, "date")
		if date == "" {
			date = text(fallback, "_id")
		}
		return eurosPerUnit(rate), date, text(fallback, "source")
	}
	if currency == "EUR" {
		return "1", end, "EUR"
	}
	return "", "", ""
}
func eurosPerUnit(raw string) string {
	r, ok := new(big.Rat).SetString(raw)
	if !ok || r.Sign() <= 0 {
		return ""
	}
	return r.Inv(r).FloatString(16)
}

func saveObservations(ctx context.Context, db *mongo.Database, group *string, rows []bson.M) error {
	writes := make([]mongo.WriteModel, 0, len(rows))
	for _, row := range rows {
		date := text(row, "_id")
		id := date
		if group != nil {
			id = *group + ":" + date
		}
		row["_id"], row["date"], row["baseGroupId"] = id, date, group
		writes = append(writes, mongo.NewUpdateOneModel().SetFilter(bson.M{"_id": id}).SetUpdate(bson.M{"$setOnInsert": row}).SetUpsert(true))
	}
	if len(writes) == 0 {
		return nil
	}
	_, err := db.Collection("exchangeRates").BulkWrite(ctx, writes)
	return err
}
