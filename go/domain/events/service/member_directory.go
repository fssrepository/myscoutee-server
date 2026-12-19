package service

import (
	"context"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	shared "github.com/fssrepository/myscoutee-server/go/common/dto"
	price "github.com/fssrepository/myscoutee-server/go/domain/payments/api"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
)

func MembersByOwners(ctx context.Context, db *mongo.Database, kind string, ids []string) ([]bson.M, error) {
	if len(ids) == 0 {
		return nil, nil
	}
	return store.Find[bson.M](ctx, db.Collection("activityMembers"), bson.M{"ownerType": kind, "ownerId": bson.M{"$in": ids}}, options.Find().SetProjection(bson.M{"ownerType": 1, "ownerId": 1, "userId": 1, "status": 1}))
}

func VIPPricingOffer(ctx context.Context, db *mongo.Database, source, uid string) (*shared.PricingConfig, error) {
	var member bson.M
	err := db.Collection("activityMembers").FindOne(ctx, bson.M{"ownerType": "event", "ownerId": source, "userId": uid, "eventVipInvitation": true, "status": bson.M{"$in": bson.A{"pending", "accepted"}}},
		options.FindOne().SetProjection(bson.M{"eventVipOfferedPricing": 1, "status": 1, "requestKind": 1, "eventVipAcceptedAtIso": 1})).Decode(&member)
	if err == mongo.ErrNoDocuments {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	if memberText(member, "eventVipAcceptedAtIso") == "" && (member["status"] != "pending" || member["requestKind"] != "invite") {
		return nil, nil
	}
	cfg, err := price.ReadPricing(bson.M{"pricing": member["eventVipOfferedPricing"]})
	if err != nil || cfg == nil || cfg.Enabled != nil && !*cfg.Enabled || cfg.Audience == nil || cfg.Audience.Enabled == nil || !*cfg.Audience.Enabled || cfg.Audience.VipPrice == nil {
		return nil, err
	}
	return cfg, nil
}

func memberProfiles(ctx context.Context, db *mongo.Database, ids []string, fields bson.M) (map[string]bson.M, error) {
	profiles := map[string]bson.M{}
	if len(ids) == 0 {
		return profiles, nil
	}
	if len(fields) > 0 {
		fields["userId"] = 1
	}
	rows, err := store.Find[bson.M](ctx, db.Collection("users"), bson.M{"userId": bson.M{"$in": util.DistinctIDs(ids)}}, options.Find().SetProjection(fields))
	if err != nil {
		return nil, err
	}
	for _, u := range rows {
		id := memberText(u, "userId")
		if profiles[id] == nil {
			profiles[id] = u
		}
	}
	return profiles, nil
}
