package service

import (
	"context"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"github.com/fssrepository/myscoutee-server/go/domain/assets/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/assets/mapper"
	groups "github.com/fssrepository/myscoutee-server/go/domain/groups/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

func ownerRequests(ctx context.Context, db *mongo.Database, owner, asset string) ([]bson.M, error) {
	if owner == "" || asset == "" {
		return nil, nil
	}
	return store.Find[bson.M](ctx, db.Collection("assetRequests"), bson.M{"ownerUserId": owner, "assetId": asset, "status": bson.M{"$ne": "D"}})
}
func LoadOccupancy(ctx context.Context, db *mongo.Database, owner, asset string, q dto.AssetAvailabilityQuery) (dto.AssetOccupancyPage[dto.AssetOccupancyRow], error) {
	var page dto.AssetOccupancyPage[dto.AssetOccupancyRow]
	rows, err := ownerRequests(ctx, db, owner, asset)
	if err != nil {
		return page, err
	}
	page = mapper.OccupancyPage(rows, q, time.Now().UTC())
	ids := []string{}
	for _, r := range page.Items {
		if r.EventID != nil {
			ids = append(ids, *r.EventID)
		}
	}
	if len(ids) == 0 {
		return page, nil
	}
	events, err := store.Find[bson.M](ctx, db.Collection("events"), bson.M{"sourceId": bson.M{"$in": util.DistinctIDs(ids)}}, options.Find().SetProjection(bson.M{"sourceId": 1, "workspaceGroupId": 1}))
	if err != nil {
		return page, err
	}
	byEvent := map[string]string{}
	groupIDs := []string{}
	for _, event := range events {
		if group := text(event, "workspaceGroupId"); group != "" {
			byEvent[text(event, "sourceId")] = group
			groupIDs = append(groupIDs, group)
		}
	}
	if len(groupIDs) == 0 {
		return page, nil
	}
	spaces, err := groups.NotificationWorkspaces(ctx, db, util.DistinctIDs(groupIDs))
	if err != nil {
		return page, err
	}
	for i, r := range page.Items {
		if r.EventID == nil {
			continue
		}
		if id := byEvent[*r.EventID]; id != "" {
			page.Items[i].WorkspaceGroupID = &id
			if name := spaces[id].Name; name != "" {
				page.Items[i].WorkspaceGroupName = &name
			}
		}
	}
	return page, nil
}
func LoadOccupancyStats(ctx context.Context, db *mongo.Database, owner, asset string, q dto.AssetAvailabilityQuery) (dto.AssetOccupancyPage[dto.AssetOccupancyStat], error) {
	rows, err := ownerRequests(ctx, db, owner, asset)
	if err != nil {
		return dto.AssetOccupancyPage[dto.AssetOccupancyStat]{}, err
	}
	return mapper.OccupancyStatsPage(owner, asset, rows, q, time.Now().UTC()), nil
}
