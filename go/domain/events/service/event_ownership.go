package service

import (
	"context"
	"strings"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
)

func SharedEvent(ctx context.Context, db *mongo.Database, id string) (bson.M, error) {
	c := db.Collection("events")
	projection := options.FindOne().SetProjection(bson.M{"sourceId": 1, "title": 1, "timeframe": 1, "subtitle": 1, "imageUrl": 1, "sourceLink": 1})
	// A direct document reference takes precedence over a logical event id.
	for _, filter := range []bson.M{
		{"_id": store.MongoID(id)},
		{"sourceId": id, "status": bson.M{"$nin": bson.A{"DR", "T", "UR", "B", "D", "I"}}},
		{"sourceId": id},
	} {
		row, err := store.One[bson.M](c.FindOne(ctx, filter, projection))
		if err != nil {
			return nil, err
		}
		if row != nil {
			return *row, nil
		}
	}
	return nil, nil
}

func FindByIDOrSourceID(ctx context.Context, db *mongo.Database, id string) (*bson.M, error) {
	return store.One[bson.M](db.Collection("events").FindOne(ctx, bson.M{"$or": bson.A{bson.M{"_id": store.MongoID(id)}, bson.M{"sourceId": id}}}, options.FindOne().SetProjection(bson.M{"sourceId": 1, "title": 1, "creatorUserId": 1, "ownerUserId": 1, "status": 1, "startAtIso": 1, "endAtIso": 1, "subEvents.id": 1, "subEvents.startAt": 1, "subEvents.endAt": 1})))
}

func ChatNavigationEvents(ctx context.Context, db *mongo.Database, ids []string) ([]bson.M, error) {
	if len(ids) == 0 {
		return nil, nil
	}
	return store.Find[bson.M](ctx, db.Collection("events"), bson.M{"sourceId": bson.M{"$in": ids}}, options.Find().SetProjection(bson.M{"sourceId": 1, "ownerUserId": 1, "creatorUserId": 1, "admins": 1, "title": 1, "pendingMembers": 1, "subEvents": 1}))
}

func NormalizedStatus(value string) string {
	switch value = strings.TrimSpace(value); value {
	case "active":
		return "A"
	case "draft":
		return "DR"
	case "trashed", "trash":
		return "T"
	case "under-review", "under review":
		return "UR"
	case "blocked":
		return "B"
	case "deleted":
		return "D"
	case "inactive":
		return "I"
	default:
		return strings.ToUpper(value)
	}
}

// ActivityEvent.getStatus treats a missing or unknown stored value as active.
func StoredStatus(event bson.M) string {
	switch value := memberText(event, "status"); value {
	case "DR", "T", "UR", "B", "D", "I":
		return value
	}
	return "A"
}
