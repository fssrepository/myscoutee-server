package service

import (
	"context"
	"strings"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/api"
	chat "github.com/fssrepository/myscoutee-base/server/go/domain/chat/service"
)

var Channels = map[string]string{"event": "mainEvent", "subEvent": "optionalSubEvent", "group": "groupSubEvent", "service": "serviceEvent", "groupSupport": "groupSupport", "cases": "case", "campaign": "campaign"}

func memberOwner(c *api.Chat) string {
	switch strings.TrimSpace(c.ChannelType) {
	case "mainEvent":
		return "event"
	case "optionalSubEvent":
		return "subEvent"
	case "groupSubEvent":
		return "group"
	case "campaign", "case", "contact", "serviceEvent", "groupSupport", "appSupport", "supportCase":
		return ""
	}
	count := 0
	for _, part := range strings.Split(c.OwnerID, ":") {
		if strings.TrimSpace(part) != "" {
			count++
		}
	}
	return []string{"", "event", "subEvent", "group"}[min(3, count)]
}

func Members(ctx context.Context, db *mongo.Database, c *api.Chat, status string, offset, limit int64) (*chat.MemberPage, error) {
	owner, id := memberOwner(c), strings.TrimSpace(c.OwnerID)
	if owner == "" || id == "" {
		return nil, nil
	}
	members := db.Collection("activityMembers")
	filter := bson.M{"ownerType": owner, "ownerId": id, "status": status}
	rows, err := store.Find[bson.M](ctx, members, filter, options.Find().SetSort(bson.D{{Key: "userId", Value: 1}}).SetProjection(bson.M{"userId": 1}).SetSkip(offset).SetLimit(limit))
	if err != nil {
		return nil, err
	}
	total, err := store.PageTotal(ctx, members, filter, offset, limit, len(rows))
	if err != nil {
		return nil, err
	}
	result := chat.MemberPage{Total: total}
	for _, row := range rows {
		id, _ := row["userId"].(string)
		result.IDs = append(result.IDs, strings.TrimSpace(id))
	}
	return &result, nil
}
