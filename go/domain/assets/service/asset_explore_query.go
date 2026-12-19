package service

import (
	"cmp"
	"context"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-server/go/domain/assets/dto"
	payments "github.com/fssrepository/myscoutee-server/go/domain/payments/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"math"
	"slices"
	"strconv"
	"strings"
	"time"
)

func visibleAssetQuery(ctx context.Context, db *mongo.Database, viewer string, q dto.AssetExploreQuery) (bson.M, error) {
	kind := strings.TrimSpace(q.Type)
	if viewer == "" || !ValidAssetType(kind) {
		return nil, nil
	}
	friends, err := (accounts.FriendshipFacts{DB: db}).LoadFriendIDs(ctx, viewer)
	if err != nil {
		return nil, err
	}
	scope := bson.A{bson.M{"visibility": bson.M{"$in": bson.A{nil, "", "Public"}}}}
	if len(friends) > 0 {
		ids := make([]string, 0, len(friends))
		for uid := range friends {
			ids = append(ids, uid)
		}
		scope = append(scope, bson.M{"visibility": "Friends only", "ownerUserId": bson.M{"$in": ids}})
	}
	filter := bson.M{"type": kind, "ownerUserId": bson.M{"$ne": viewer}, "status": bson.M{"$in": bson.A{"A", "active"}}, "$or": scope}
	if category := strings.TrimSpace(q.Category); category != "" {
		filter["category"] = category
	}
	return filter, nil
}

func assetCards(ctx context.Context, db *mongo.Database, viewer string, rows []bson.M) ([]dto.Asset, error) {
	audience, err := loadAssetAudience(ctx, db, rows, viewer)
	if err != nil {
		return nil, err
	}
	result := make([]dto.Asset, 0, len(rows))
	now := time.Now().UnixMilli()
	for _, row := range rows {
		if text(row, "assetId") == "" {
			continue
		}
		d, err := audience.detail(row, viewer, now)
		if err != nil {
			return nil, err
		}
		result = append(result, assetCard(d))
	}
	return result, nil
}

func QueryVisibleAssets(ctx context.Context, db *mongo.Database, user bson.M, q dto.AssetExploreQuery) ([]dto.Asset, error) {
	viewer := AssetAccount(user)
	filter, err := visibleAssetQuery(ctx, db, viewer, q)
	if err != nil || filter == nil {
		return []dto.Asset{}, err
	}
	profile, err := store.One[bson.M](db.Collection("users").FindOne(ctx, bson.M{"userId": viewer}, options.FindOne().SetProjection(bson.M{"affinity": 1})))
	if err != nil {
		return nil, err
	}
	rows, err := store.Find[bson.M](ctx, db.Collection("assets"), filter)
	if err != nil {
		return nil, err
	}
	number := func(row bson.M, key string) float64 {
		if v := assetNumber(row, key); v != nil {
			return *v
		}
		return 0
	}
	affinity := 0.0
	if profile != nil {
		affinity = max(0, number(*profile, "affinity"))
	}
	score := func(row bson.M) float64 {
		value, boost := number(row, "affinity"), number(row, "boost")
		if affinity > 0 && value > 0 {
			return boost - math.Abs(affinity-value)/10000
		}
		return boost + value/10000
	}
	slices.SortStableFunc(rows, func(a, b bson.M) int {
		return cmp.Or(cmp.Compare(score(b), score(a)), strings.Compare(text(a, "title"), text(b, "title")), strings.Compare(text(a, "assetId"), text(b, "assetId")))
	})
	return assetCards(ctx, db, viewer, rows)
}

func numericExpression(input string, fallback int) bson.M {
	return bson.M{"$convert": bson.M{"input": input, "to": "double", "onError": fallback, "onNull": fallback}}
}

func availableQuantity(start, end string) bson.M {
	fallback := bson.M{"$cond": bson.A{bson.M{"$eq": bson.A{"$type", "Supplies"}}, bson.M{"$max": bson.A{1, numericExpression("$capacityTotal", 0)}}, 1}}
	present := bson.M{"$ne": bson.A{bson.M{"$type": "$quantity"}, "missing"}}
	total := bson.M{"$cond": bson.A{present, numericExpression("$quantity", 0), fallback}}
	reserved := bson.M{"$literal": 0}
	if start != "" && end != "" {
		pred := bson.M{"$and": bson.A{
			bson.M{"$ne": bson.A{"$$request.status", "D"}}, bson.M{"$ne": bson.A{"$$request.status", "deleted"}},
			bson.M{"$or": bson.A{
				bson.M{"$eq": bson.A{"$$request.status", "accepted"}},
				bson.M{"$eq": bson.A{"$$request.requestKind", "manual"}},
				bson.M{"$and": bson.A{bson.M{"$eq": bson.A{"$$request.status", "pending"}}, bson.M{"$eq": bson.A{"$$request.requestKind", "borrow"}}}},
			}},
			bson.M{"$ne": bson.A{"$$request.booking.inventoryApplied", true}},
			bson.M{"$lt": bson.A{"$$request.booking.startAtIso", bson.M{"$literal": end}}},
			bson.M{"$lt": bson.A{bson.M{"$literal": start}, "$$request.booking.endAtIso"}},
		}}
		requests := bson.M{"$filter": bson.M{"input": bson.M{"$ifNull": bson.A{"$requests", bson.A{}}}, "as": "request", "cond": pred}}
		quantity := bson.M{"$max": bson.A{1, numericExpression("$$request.booking.quantity", 1)}}
		reserved = bson.M{"$sum": bson.M{"$map": bson.M{"input": requests, "as": "request", "in": quantity}}}
	}
	return bson.M{"$max": bson.A{0, bson.M{"$subtract": bson.A{total, reserved}}}}
}

func assetExplorePipeline(filter bson.M, q dto.AssetExploreQuery, start, size int) mongo.Pipeline {
	sort := bson.D{{Key: "assetExploreAvailability", Value: -1}, {Key: "assetExplorePrice", Value: 1}}
	switch strings.TrimSpace(q.Order) {
	case "lowest-price":
		sort[0], sort[1] = sort[1], sort[0]
	case "fewest-policies":
		sort = bson.D{{Key: "assetExplorePolicyCount", Value: 1}, sort[0]}
	}
	for _, k := range []string{"title", "ownerUserId", "assetId"} {
		sort = append(sort, bson.E{Key: k, Value: 1})
	}
	sortField := bson.M{}
	if strings.TrimSpace(q.Order) == "fewest-policies" {
		sortField["assetExplorePolicyCount"] = bson.M{"$cond": bson.A{bson.M{"$eq": bson.A{"$policiesEnabled", true}}, bson.M{"$size": bson.M{"$ifNull": bson.A{"$policies", bson.A{}}}}, 0}}
	} else {
		sortField["assetExplorePrice"] = numericExpression("$pricing.basePrice", 0)
	}
	return mongo.Pipeline{
		{{Key: "$match", Value: filter}},
		{{Key: "$addFields", Value: bson.M{"assetExploreAvailability": availableQuantity(strings.TrimSpace(q.StartAtISO), strings.TrimSpace(q.EndAtISO))}}},
		{{Key: "$match", Value: bson.M{"assetExploreAvailability": bson.M{"$gt": 0}}}},
		{{Key: "$facet", Value: bson.M{
			"metadata": bson.A{bson.M{"$count": "total"}},
			"items":    bson.A{bson.M{"$addFields": sortField}, bson.M{"$sort": sort}, bson.M{"$skip": start}, bson.M{"$limit": size}},
		}}},
	}
}

func QueryVisibleAssetsPage(ctx context.Context, db *mongo.Database, user bson.M, q dto.AssetExploreQuery) (dto.AssetExplorePage, error) {
	page := dto.AssetExplorePage{Items: []dto.Asset{}, CheckoutResultStates: map[string]string{}}
	viewer := AssetAccount(user)
	filter, err := visibleAssetQuery(ctx, db, viewer, q)
	if err != nil || filter == nil {
		return page, err
	}
	size, start := 20, 0
	if q.PageSize != nil {
		size = min(100, max(1, *q.PageSize))
	}
	if offset, err := strconv.ParseInt(strings.TrimSpace(q.Cursor), 10, 32); err == nil {
		start = max(0, int(offset))
	} else if q.Page != nil {
		start = max(0, *q.Page) * size
	}
	rows, err := db.Collection("assets").Aggregate(ctx, assetExplorePipeline(filter, q, start, size))
	if err != nil {
		return page, err
	}
	defer rows.Close(ctx)
	var batch struct {
		Metadata []struct {
			Total int `bson:"total"`
		} `bson:"metadata"`
		Items []bson.M `bson:"items"`
	}
	if !rows.Next(ctx) {
		return page, rows.Err()
	}
	if err = rows.Decode(&batch); err != nil {
		return page, err
	}
	if len(batch.Metadata) > 0 {
		page.Total = batch.Metadata[0].Total
	}
	if next := start + len(batch.Items); next < page.Total {
		page.NextCursor = new(strconv.Itoa(next))
	}
	page.Items, err = assetCards(ctx, db, viewer, batch.Items)
	if err != nil {
		return page, err
	}
	ids := make([]string, 0, len(page.Items))
	for _, item := range page.Items {
		ids = append(ids, item.ID)
	}
	page.CheckoutResultStates, _, err = payments.LoadCardStates(ctx, db, viewer, ids)
	return page, err
}
