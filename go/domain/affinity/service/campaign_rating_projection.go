package service

import (
	"cmp"
	"context"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"slices"
)

func backfillCampaignRatings(ctx context.Context, db *mongo.Database) error {
	old, err := store.Find[bson.M](ctx, db.Collection("campaignRatingSummaries"), bson.M{}, options.Find().SetProjection(bson.M{"rate": 1}))
	if err != nil {
		return err
	}
	rates, err := store.Find[bson.M](ctx, db.Collection("userRates"), bson.M{"campaignId": bson.M{"$exists": true, "$nin": bson.A{nil, ""}}}, options.Find().SetProjection(bson.M{"mode": 1, "ownerUserId": 1, "relatedUserId": 1}))
	if err != nil {
		return err
	}
	for _, r := range old {
		rates = append(rates, object(r["rate"]))
	}
	return recomputeRatingEdges(ctx, db, rates)
}
func campaignAverage(key pairKey, evidence []bson.M) bson.M {
	var singles []bson.M
	campaign, met := false, false
	for _, r := range evidence {
		if field(r, "mode") != "single" {
			continue
		}
		singles = append(singles, r)
		campaign = campaign || field(r, "campaignId") != ""
		met = met || r["met"] == true
	}
	if !campaign {
		return nil
	}
	slices.SortStableFunc(singles, func(a, b bson.M) int { return cmp.Compare(field(b, "updatedDate"), field(a, "updatedDate")) })
	average := func(actor string) float64 {
		// An actor's own score takes precedence over a cached reciprocal score for that context.
		seen := map[string]bool{}
		sum := 0.
		for _, source := range []string{"scoreGiven", "scoreReceived"} {
			for _, r := range singles {
				if (field(r, "ownerUserId") == actor) != (source == "scoreGiven") {
					continue
				}
				id := field(r, "campaignId")
				if n := number(r[source], 0); n > 0 && !seen[id] {
					sum += n
					seen[id] = true
				}
			}
		}
		return sum / float64(max(1, len(seen)))
	}
	summary := bson.M{"_id": "campaign-average:" + key.left + ":" + key.right, "mode": "single", "ownerUserId": key.left, "relatedUserId": key.right, "met": met, "scoreGiven": average(key.left), "scoreReceived": average(key.right)}
	for _, k := range []string{"createdDate", "updatedDate", "eventName", "metEventId", "distanceMetersExact", "socialContext", "bridgeUserId", "bridgeCount"} {
		if v := singles[0][k]; v != nil {
			summary[k] = v
		}
	}
	return summary
}
func campaignProjections(ctx context.Context, db *mongo.Database, pairs map[pairKey][]bson.M) (map[pairKey]bson.M, error) {
	summaries := map[pairKey]bson.M{}
	var rows []bson.M
	for key, evidence := range pairs {
		if r := campaignAverage(key, evidence); r != nil {
			rows = append(rows, r)
			summaries[key] = r
		}
	}
	if _, err := applyAffinity(ctx, db, rows, nil); err != nil {
		return nil, err
	}
	writes := make([]mongo.WriteModel, 0, len(pairs))
	for key := range pairs {
		id := key.left + ":" + key.right
		filter := bson.M{"_id": id}
		if r := summaries[key]; r != nil {
			doc := bson.M{"_id": id, "leftUserId": key.left, "rightUserId": key.right, "rate": r, "version": 1}
			writes = append(writes, mongo.NewReplaceOneModel().SetFilter(filter).SetReplacement(doc).SetUpsert(true))
		} else {
			writes = append(writes, mongo.NewDeleteOneModel().SetFilter(filter))
		}
	}
	_, err := db.Collection("campaignRatingSummaries").BulkWrite(ctx, writes, options.BulkWrite().SetOrdered(false))
	return summaries, err
}
