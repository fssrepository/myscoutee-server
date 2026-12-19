package service

import (
	"context"
	"net/url"
	"strings"
	"unicode"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

func providerText(v string, max int) bool {
	return v != "" && util.Length(v) <= max && strings.IndexFunc(v, unicode.IsControl) < 0
}
func providerURL(v string) bool {
	if !providerText(v, 2048) || strings.ContainsAny(v, " \\<>\"{}|^\x60") {
		return false
	}
	u, err := url.Parse(v)
	if err != nil || u.Scheme != "https" || u.Hostname() == "" || u.User != nil {
		return false
	}
	for _, r := range u.Hostname() {
		if !(r >= 'a' && r <= 'z' || r >= 'A' && r <= 'Z' || r >= '0' && r <= '9' || r == '.' || r == '-' || r == ':') {
			return false
		}
	}
	return true
}
func AvailableProviders(ctx context.Context, db *mongo.Database) ([]bson.M, int) {
	rows, err := store.Find[bson.M](ctx, db.Collection("communityProviders"), bson.M{"enabled": true}, options.Find().SetSort(bson.D{{Key: "sortOrder", Value: 1}, {Key: "name", Value: 1}, {Key: "_id", Value: 1}}))
	if err != nil {
		return nil, 503
	}
	items := make([]bson.M, 0, len(rows))
	for _, r := range rows {
		id := strings.TrimSpace(documentID(r))
		name, purpose, link := strings.TrimSpace(text(r, "name")), strings.TrimSpace(text(r, "purpose")), strings.TrimSpace(text(r, "url"))
		if !providerText(id, 80) || !providerText(name, 120) || !providerText(purpose, 240) || !providerURL(link) {
			return nil, 500
		}
		items = append(items, bson.M{"id": strings.ToLower(id), "name": name, "purpose": purpose, "url": link, "configured": r["configured"] == true, "available": r["available"] == true})
	}
	return items, 200
}
