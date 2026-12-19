package service

import (
	"cmp"
	"context"
	"strings"
	"time"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/mapper"
	assets "github.com/fssrepository/myscoutee-server/go/domain/assets/service"
	"github.com/fssrepository/myscoutee-server/go/domain/content/dto"
	events "github.com/fssrepository/myscoutee-server/go/domain/events/service"
)

func CreateToken(ctx context.Context, db *mongo.Database, input dto.ShareTokenCreateRequest) (string, error) {
	kind, id := strings.TrimSpace(input.Kind), strings.TrimSpace(input.EntityID)
	if id == "" || kind != "event" && kind != "asset" && kind != "adminHelp" {
		return "", nil
	}
	now := time.Now()
	token := "myscoutee:token:" + util.UUID()
	_, err := db.Collection("shareTokens").InsertOne(ctx, bson.M{"token": token, "kind": kind, "entityId": id,
		"assetType": strings.TrimSpace(input.AssetType), "ownerUserId": strings.TrimSpace(input.OwnerUserID),
		"createdAtIso": util.ISO(now), "expiresAtIso": util.ISO(now.Add(24 * time.Hour))})
	if err != nil {
		return "", err
	}
	return token, nil
}

func ResolveToken(ctx context.Context, db *mongo.Database, token string) (bson.M, error) {
	token = strings.TrimSpace(token)
	if token == "" {
		return nil, nil
	}
	saved, err := store.One[bson.M](db.Collection("shareTokens").FindOne(ctx, bson.M{"token": token}))
	if err != nil || saved == nil {
		return nil, err
	}
	t := mapper.Text
	expires := util.ParseExactInstant(t(*saved, "expiresAtIso"))
	if expires == nil || !expires.After(time.Now()) {
		return nil, nil
	}
	id := t(*saved, "entityId")
	kind, _ := (*saved)["kind"].(string)
	result := bson.M{"kind": kind, "entityId": id, "assetType": nil, "ownerUserId": nil, "imageUrl": nil}
	switch kind {
	case "adminHelp":
		result["ownerUserId"], result["url"] = t(*saved, "ownerUserId"), id
		result["title"], result["subtitle"] = "Shared help view", "MyScoutee support session"
		result["description"] = "The user allowed MyScoutee admin to open their current app view."
		return result, nil
	case "event", "asset":
	default:
		return nil, nil
	}
	if id == "" {
		return nil, nil
	}
	var source bson.M
	if kind == "event" {
		source, err = events.SharedEvent(ctx, db, id)
	} else {
		source, err = assets.SharedAsset(ctx, db, id)
	}
	if err != nil || source == nil {
		return nil, err
	}
	result["title"], result["imageUrl"], result["url"] = t(source, "title"), t(source, "imageUrl"), t(source, "sourceLink")
	if kind == "event" {
		result["entityId"] = cmp.Or(t(source, "sourceId"), id)
		result["subtitle"], result["description"] = t(source, "timeframe"), t(source, "subtitle")
	} else {
		typ := cmp.Or(t(source, "type"), t(*saved, "assetType"))
		result["entityId"], result["assetType"], result["ownerUserId"] = cmp.Or(t(source, "assetId"), id), typ, t(source, "ownerUserId")
		parts := []string{}
		for _, part := range []string{typ, t(source, "city")} {
			if part != "" {
				parts = append(parts, part)
			}
		}
		result["subtitle"], result["description"] = strings.Join(parts, " - "), cmp.Or(t(source, "details"), t(source, "subtitle"))
	}
	return result, nil
}
