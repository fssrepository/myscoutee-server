package service

import (
	"context"
	"errors"
	"fmt"
	"net/url"
	"slices"
	"strings"
	"unicode"

	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

func AvailableProviders(ctx context.Context, db *mongo.Database) ([]bson.M, error) {
	cur, err := db.Collection("paymentProviders").Find(ctx, bson.M{"enabled": true}, options.Find().SetSort(bson.D{{Key: "sortOrder", Value: 1}, {Key: "label", Value: 1}, {Key: "_id", Value: 1}}))
	if err != nil {
		return nil, errors.New("Unable to read payment providers.")
	}
	defer cur.Close(ctx)
	result := []bson.M{}
	seen := map[string]bool{}
	for cur.Next(ctx) {
		var row bson.M
		if cur.Decode(&row) != nil {
			return nil, errors.New("Payment provider catalog contains an incomplete record.")
		}
		provider, err := paymentProvider(row)
		if err != nil {
			return nil, err
		}
		id := provider["id"].(string)
		if id != "stripe" && id != "barion" {
			return nil, fmt.Errorf("Enabled payment provider '%s' has no registered PaymentProcessor.", id)
		}
		seen[id] = true
		result = append(result, provider)
	}
	if cur.Err() != nil {
		return nil, errors.New("Unable to read payment providers.")
	}
	var missing []string
	for _, id := range []string{"barion", "stripe"} {
		if !seen[id] {
			missing = append(missing, id)
		}
	}
	if len(missing) > 0 {
		return nil, fmt.Errorf("Registered PaymentProcessor implementations are missing from the enabled Mongo payment-provider catalog: [%s].", strings.Join(missing, ", "))
	}
	return result, nil
}

func paymentProvider(row bson.M) (bson.M, error) {
	text := func(key string) string { s, _ := row[key].(string); return strings.TrimSpace(s) }
	id, label := strings.ToLower(text("_id")), text("label")
	if id == "" || label == "" {
		return nil, errors.New("Payment provider catalog contains an incomplete record.")
	}
	result := bson.M{"id": id, "label": label, "logoUrl": nil, "logoAlt": nil, "palette": nil}
	if logo := text("logoUrl"); logo != "" {
		u, err := url.Parse(logo)
		if err != nil || util.Length(logo) > 2048 || strings.ContainsAny(logo, "\\?# ") || strings.IndexFunc(logo, unicode.IsControl) >= 0 ||
			!(u.Scheme == "https" && u.Hostname() != "" && u.User == nil || u.Scheme == "" && u.Host == "" && (strings.HasPrefix(u.Path, "assets/") || strings.HasPrefix(u.Path, "/assets/")) && !slices.Contains(strings.Split(u.Path, "/"), "..")) {
			return nil, errors.New("Payment provider catalog contains invalid logoUrl.")
		}
		result["logoUrl"] = logo
	}
	if alt := text("logoAlt"); alt != "" {
		if util.Length(alt) > 160 || strings.IndexFunc(alt, unicode.IsControl) >= 0 {
			return nil, errors.New("Payment provider catalog contains invalid logoAlt.")
		}
		result["logoAlt"] = alt
	}
	if palette := strings.ToLower(text("palette")); palette != "" {
		if !slices.Contains(strings.Fields("slate blue sky cyan teal green mint violet purple pink rose red orange amber gold brown"), palette) {
			return nil, errors.New("Payment provider catalog contains invalid palette.")
		}
		result["palette"] = palette
	}
	return result, nil
}
