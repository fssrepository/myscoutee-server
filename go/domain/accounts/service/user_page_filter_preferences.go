package service

import (
	"context"
	"errors"
	"strings"
	"time"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"github.com/fssrepository/myscoutee-server/go/domain/accounts/document"
)

var ErrPageFilter = errors.New("invalid event filters")

func PageFilter(ctx context.Context, db *mongo.Database, id, page string, save *document.EventExploreFilters) (*document.EventExploreFilters, error) {
	if page != "event-explore" {
		return nil, ErrPageFilter
	}
	query := bson.M{"_id": id + ":" + page, "userId": id, "pageKey": page}
	coll := db.Collection("userPageFilterPreferences")
	if save == nil {
		row, err := store.One[document.UserPageFilterPreferences](coll.FindOne(ctx, query))
		if err != nil {
			return nil, err
		}
		if row == nil {
			return &document.EventExploreFilters{}, nil
		}
		return &row.Filters, nil
	}
	save.Topic = strings.TrimSpace(save.Topic)
	save.Mode = strings.TrimSpace(save.Mode)
	switch save.Mode {
	case "", "Casual", "Tournament", "Mingle":
	default:
		return nil, ErrPageFilter
	}
	if util.Length(save.Topic) > 200 {
		return nil, ErrPageFilter
	}
	_, err := coll.UpdateOne(ctx, query, bson.M{"$set": bson.M{"filters": save, "updatedAt": util.ISO(time.Now())}}, options.UpdateOne().SetUpsert(true))
	return nil, err
}
