package service

import (
	"context"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/mapper"
	"github.com/fssrepository/myscoutee-base/server/go/domain/integrations/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"maps"
	"slices"
	"strings"
)

func EventOwnership(ctx context.Context, db *mongo.Database, owner, name, resource string) (bool, error) {
	collection := "events"
	filter := bson.M{"ownerUserId": owner}
	switch name {
	case service.AssetChanged:
		collection = "assets"
		filter["assetId"] = resource
	case service.EventChanged, service.EventEncounters:
		filter = ownedEvent(owner, resource)
	default:
		return false, nil
	}
	err := db.Collection(collection).FindOne(ctx, filter, options.FindOne().SetProjection(bson.M{"_id": 1})).Err()
	if err == mongo.ErrNoDocuments {
		return false, nil
	}
	return err == nil, err
}

func ownedEvent(owner, id string) bson.M {
	return bson.M{"ownerUserId": owner, "sourceId": id, "$or": bson.A{bson.M{"creatorUserId": owner}, bson.M{"admins": owner}}}
}

func Event(ctx context.Context, db *mongo.Database, owner, eventID string) (bson.M, int) {
	var row bson.M
	err := db.Collection("events").FindOne(ctx, ownedEvent(owner, eventID), options.FindOne().SetProjection(bson.M{"title": 1, "status": 1, "sourceLink": 1, "mode": 1, "mingleConfiguration": 1})).Decode(&row)
	if err == mongo.ErrNoDocuments {
		return nil, 404
	}
	if err != nil {
		return nil, 503
	}
	result, err := mappedResource(ctx, db, owner, "event", eventID, row)
	if err != nil {
		return nil, 503
	}
	return result, 200
}

func mappedResource(ctx context.Context, db *mongo.Database, owner, kind, eventID string, row bson.M) (bson.M, error) {
	var mapping struct {
		ID *string `bson:"externalId"`
	}
	err := db.Collection("integrationExternalIds").FindOne(ctx, bson.M{"ownerUserId": owner, "resourceType": kind, "internalId": eventID}, options.FindOne().SetProjection(bson.M{"externalId": 1})).Decode(&mapping)
	if err != nil && err != mongo.ErrNoDocuments {
		return nil, err
	}
	if kind != "event" {
		return bson.M{"id": mapping.ID, "externalId": eventID, "title": mapper.Nullable(mapper.Text(row, "title")), "status": mapper.Nullable(mapper.Text(row, "status"))}, nil
	}
	status := mapper.Text(row, "status")
	switch status {
	case "A", "DR", "T", "UR", "B", "D", "I":
	default:
		status = "A"
	}
	mode := "Casual"
	switch strings.ToLower(mapper.Text(row, "mode")) {
	case "tournament":
		mode = "Tournament"
	case "mingle":
		mode = "Mingle"
	}
	var config bson.M
	if value, ok := row["mingleConfiguration"].(bson.M); ok {
		config = bson.M{}
		for _, field := range []string{"groupSize", "plannedRounds", "roundDurationMinutes", "breakDurationMinutes", "requireGenderBalance"} {
			config[field] = value[field]
		}
	}
	return bson.M{"id": mapping.ID, "externalId": eventID, "title": row["title"], "status": status, "sourceLink": row["sourceLink"], "mode": mode, "mingleConfiguration": config}, nil
}

type encounterPair struct{ first, second string }
type mingleRound struct {
	Tables []struct {
		Members []string `bson:"memberUserIds"`
	} `bson:"tables"`
}

func encounterPairs(rounds []mingleRound) []encounterPair {
	unique := map[encounterPair]bool{}
	for _, round := range rounds {
		for _, table := range round.Tables {
			ids := slices.DeleteFunc(table.Members, func(id string) bool { return strings.TrimSpace(id) == "" })
			slices.Sort(ids)
			ids = slices.Compact(ids)
			for i, first := range ids {
				for _, second := range ids[i+1:] {
					unique[encounterPair{first, second}] = true
				}
			}
		}
	}
	pairs := make([]encounterPair, 0, len(unique))
	for pair := range unique {
		pairs = append(pairs, pair)
	}
	slices.SortFunc(pairs, func(a, b encounterPair) int {
		if a.first != b.first {
			return strings.Compare(a.first, b.first)
		}
		return strings.Compare(a.second, b.second)
	})
	return pairs
}

func Encounters(ctx context.Context, db *mongo.Database, owner, eventID string, offset, limit int) (bson.M, int) {
	if offset < 0 || limit < 1 || limit > 1000 {
		return nil, 400
	}
	return completedEncounters(ctx, db, owner, eventID, offset, limit)
}

func completedEncounters(ctx context.Context, db *mongo.Database, owner, eventID string, offset, limit int) (bson.M, int) {
	event, status := Event(ctx, db, owner, eventID)
	if status != 200 {
		return nil, status
	}
	if event["mode"] != "Mingle" {
		return nil, 409
	}
	var session struct {
		Revision int32 `bson:"revision"`
	}
	filter := bson.M{"eventId": eventID, "status": "COMPLETED"}
	err := db.Collection("activityMingleSessions").FindOne(ctx, filter, options.FindOne().SetProjection(bson.M{"revision": 1})).Decode(&session)
	if err == mongo.ErrNoDocuments {
		return nil, 409
	}
	if err != nil {
		return nil, 503
	}
	rounds, err := store.Find[mingleRound](ctx, db.Collection("activityMingleRounds"), filter, options.Find().SetProjection(bson.M{"tables.memberUserIds": 1}))
	if err != nil {
		return nil, 503
	}
	all := encounterPairs(rounds)
	first := min(len(all), offset)
	end := min(len(all), first+limit)
	ids := map[string]bool{}
	for _, pair := range all[first:end] {
		ids[pair.first] = true
		ids[pair.second] = true
	}
	mappings := map[string]string{}
	if len(ids) > 0 {
		type externalID struct {
			Internal string `bson:"internalId"`
			External string `bson:"externalId"`
		}
		rows, err := store.Find[externalID](ctx, db.Collection("integrationExternalIds"), bson.M{"ownerUserId": owner, "resourceType": "participant", "internalId": bson.M{"$in": slices.Collect(maps.Keys(ids))}}, options.Find().SetProjection(bson.M{"internalId": 1, "externalId": 1}))
		if err != nil {
			return nil, 503
		}
		for _, row := range rows {
			mappings[row.Internal] = row.External
		}
	}
	participants := map[string]bson.M{}
	for id := range ids {
		var mapped any
		if value, ok := mappings[id]; ok {
			mapped = value
		}
		participants[id] = bson.M{"id": mapped, "externalId": util.NameUUID("participant:" + owner + ":" + id)}
	}
	pairs := make([]bson.M, 0, end-first)
	for _, pair := range all[first:end] {
		pairs = append(pairs, bson.M{"first": participants[pair.first], "second": participants[pair.second]})
	}
	var next any
	if end < len(all) {
		next = end
	}
	return bson.M{"id": event["id"], "externalId": eventID, "revision": session.Revision, "pairs": pairs, "total": len(all), "nextOffset": next}, 200
}
