package service

import (
	"context"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"time"
)

type CampaignRating struct {
	Score    float64
	Updated  string
	Snapshot any
}
type campaignEvidence struct {
	Owner     string            `bson:"ownerUserId"`
	Mode      string            `bson:"mode"`
	Campaign  string            `bson:"campaignId"`
	Created   string            `bson:"createdDate"`
	Updated   string            `bson:"updatedDate"`
	Score     *float64          `bson:"scoreGiven"`
	Snapshots map[string]bson.M `bson:"ratingSnapshots"`
}

func CampaignEvidence(ctx context.Context, db *mongo.Database, viewer, target string, ids []string) (map[string]CampaignRating, map[string]time.Time, error) {
	votes := map[string]CampaignRating{}
	dates := map[string]time.Time{}
	filter := bson.M{"ownerUserId": viewer, "mode": "single", "campaignId": bson.M{"$in": ids}, "scoreGiven": bson.M{"$ne": nil}}
	if target != "" {
		filter = bson.M{"aggregated": bson.M{"$ne": true}, "campaignId": bson.M{"$ne": nil}, "$or": bson.A{
			bson.M{"mode": "single", "ownerUserId": viewer, "relatedUserId": target}, bson.M{"mode": "single", "ownerUserId": target, "relatedUserId": viewer},
			bson.M{"mode": "pair", "relatedUserId": viewer, "secondaryRelatedUserId": target}, bson.M{"mode": "pair", "relatedUserId": target, "secondaryRelatedUserId": viewer}}}
	} else if len(ids) == 0 {
		return votes, dates, nil
	}
	projection := bson.M{"mode": 1, "campaignId": 1, "ownerUserId": 1, "createdDate": 1, "updatedDate": 1, "scoreGiven": 1, "ratingSnapshots": 1}
	rows, err := store.Find[campaignEvidence](ctx, db.Collection("userRates"), filter, options.Find().SetProjection(projection))
	if err != nil {
		return nil, nil, err
	}
	for _, r := range rows {
		if r.Campaign == "" {
			continue
		}
		if target != "" {
			stamp := r.Updated
			if stamp == "" {
				stamp = r.Created
			}
			if at := util.ParseExactInstant(stamp); at != nil && at.After(dates[r.Campaign]) {
				dates[r.Campaign] = *at
			}
		}
		if r.Mode != "single" || r.Owner != viewer || r.Score == nil {
			continue
		}
		if prev, ok := votes[r.Campaign]; ok && prev.Updated >= r.Updated {
			continue
		}
		rating := CampaignRating{Score: *r.Score, Updated: r.Updated}
		if v := r.Snapshots[viewer]; v != nil {
			rating.Snapshot = bson.M{"version": v["version"], "profileType": v["profileType"], "criteria": v["criteria"], "average": v["average"]}
		}
		votes[r.Campaign] = rating
	}
	return votes, dates, nil
}
