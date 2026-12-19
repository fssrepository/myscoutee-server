package service

import (
	"cmp"
	"context"
	"maps"
	"math"
	"slices"
	"unicode/utf16"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

type pairKey struct{ left, right string }

func pairOf(row bson.M) pairKey {
	if field(row, "campaignId") != "" {
		return pairKey{}
	}
	return ratingPair(row)
}

func ratingPair(row bson.M) pairKey {
	first, second := field(row, "relatedUserId"), field(row, "ownerUserId")
	if field(row, "mode") == "pair" {
		second = field(row, "secondaryRelatedUserId")
	}
	if first == "" || second == "" || first == second {
		return pairKey{}
	}
	if slices.Compare(utf16.Encode([]rune(first)), utf16.Encode([]rune(second))) > 0 {
		first, second = second, first
	}
	return pairKey{first, second}
}

func rating(row bson.M) float64 {
	score := number(row["scoreGiven"], 0)
	if score <= 0 {
		score = number(row["scoreReceived"], 0)
	}
	if score >= 1 && score <= 10 {
		return score
	}
	return 0
}

var ratingCriteria = map[string][]string{
	"dating":           {"attraction", "personality", "interests", "values"},
	"dating-pair":      {"chemistry", "interests", "values", "compatibility"},
	"campaign":         {"relevance", "appeal", "clarity", "collaboration"},
	"work":             {"fit", "interests", "communication", "collaboration"},
	"service-interest": {"relevance", "clarity", "confidence", "value"},
	"service":          {"quality", "reliability", "communication", "value"},
}
var pairCriteria = ratingCriteria["dating-pair"]

func validRatingSnapshot(detail bson.M, score float64) bool {
	criteria := ratingCriteria[field(detail, "profileType")]
	values := object(detail["criteria"])
	if len(criteria) == 0 || number(detail["version"], 0) != 1 || len(values) != len(criteria) {
		return false
	}
	sum := 0.
	for _, name := range criteria {
		v := number(values[name], 0)
		if v < 1 || v > 10 || math.Trunc(v) != v {
			return false
		}
		sum += v
	}
	avg := sum / float64(len(criteria))
	return math.Abs(avg-number(detail["average"], 0)) < 1e-6 && math.Abs(avg-score) < 1e-6
}

func pairSummary(pair pairKey, rows []bson.M) bson.M {
	var latest bson.M
	seen, rated, bridges := map[string]bool{}, map[string]bool{}, map[string]bool{}
	total := 0.0
	criteria := map[string]float64{}
	detailed, social := 0, false
	// The aggregation orders equal pairs by date and document id descending.
	for _, row := range rows {
		if field(row, "campaignId") != "" {
			continue
		}
		voter := field(row, "ownerUserId")
		if field(row, "mode") == "single" {
			if number(row["scoreGiven"], 0) > 0 {
				rated[voter] = true
			}
			if number(row["scoreReceived"], 0) > 0 {
				rated[field(row, "relatedUserId")] = true
			}
			continue
		}
		score := rating(row)
		if row["aggregated"] == true || voter == "" || score == 0 || seen[voter] {
			continue
		}
		if latest == nil {
			latest = row
		}
		seen[voter] = true
		total += score
		if row["socialContext"] == "separated-friends" {
			social = true
			bridge := voter
			if bridge == pair.left || bridge == pair.right {
				bridge = field(row, "bridgeUserId")
			}
			if bridge != "" && bridge != pair.left && bridge != pair.right {
				bridges[bridge] = true
			}
		}
		detail := object(object(row["ratingSnapshots"])[voter])
		if field(detail, "profileType") == "dating-pair" && validRatingSnapshot(detail, score) {
			for _, key := range pairCriteria {
				criteria[key] += number(object(detail["criteria"])[key], 0)
			}
			detailed++
		}
	}
	if latest == nil {
		return nil
	}
	summary := bson.M{"mode": "pair", "aggregated": true, "relatedUserId": pair.left, "secondaryRelatedUserId": pair.right,
		"ratedUserIds": slices.Sorted(maps.Keys(rated)), "voteCount": len(seen), "detailedVoteCount": detailed, "scoreReceived": total / float64(len(seen)), "bridgeCount": len(bridges)}
	if summary["ratedUserIds"].([]string) == nil {
		summary["ratedUserIds"] = []string{}
	}
	if social {
		summary["socialContext"] = "separated-friends"
	}
	if len(bridges) > 0 {
		summary["bridgeUserId"] = slices.Min(slices.Collect(maps.Keys(bridges)))
	}
	if detailed > 0 {
		avg := 0.0
		for _, key := range pairCriteria {
			criteria[key] /= float64(detailed)
			avg += criteria[key]
		}
		summary["ratingSnapshots"] = bson.M{"aggregate": bson.M{"version": 1, "profileType": "dating-pair", "criteria": criteria, "average": avg / float64(len(pairCriteria))}}
	}
	for _, key := range []string{"createdDate", "updatedDate", "distanceMetersExact"} {
		if latest[key] != nil {
			summary[key] = latest[key]
		}
	}
	if summary["createdDate"] == nil && latest["updatedDate"] != nil {
		summary["createdDate"] = latest["updatedDate"]
	}
	return summary
}

func pairWrites(batch map[pairKey][]bson.M, writes []mongo.WriteModel) []mongo.WriteModel {
	for key, rows := range batch {
		if !slices.ContainsFunc(rows, func(row bson.M) bool { return row["mode"] == "pair" && field(row, "campaignId") == "" }) {
			continue
		}
		filter := bson.M{"_id": "pair-average:" + key.left + ":" + key.right}
		if summary := pairSummary(key, rows); summary != nil {
			writes = append(writes, mongo.NewReplaceOneModel().SetFilter(filter).SetReplacement(summary).SetUpsert(true))
		} else {
			writes = append(writes, mongo.NewDeleteOneModel().SetFilter(filter))
		}
	}

	return writes
}

func persistRatings(ctx context.Context, db *mongo.Database, rates, evidence []bson.M) (map[string]bson.M, error) {
	users, err := applyAffinity(ctx, db, rates, evidence)
	if err != nil {
		return nil, err
	}
	var writes []mongo.WriteModel
	batch := map[pairKey][]bson.M{}
	replaced := map[string]bool{}
	for _, r := range rates {
		writes = append(writes, mongo.NewReplaceOneModel().SetFilter(bson.M{"_id": r["_id"]}).SetReplacement(r).SetUpsert(true))
		replaced[rateID(r)] = true
		if key := ratingPair(r); key.left != "" {
			batch[key] = append(batch[key], r)
		}
	}
	for _, r := range evidence {
		if key := ratingPair(r); batch[key] != nil && !replaced[rateID(r)] {
			batch[key] = append(batch[key], r)
		}
	}
	for _, rows := range batch {
		slices.SortStableFunc(rows, func(a, b bson.M) int {
			if c := cmp.Compare(field(b, "updatedDate"), field(a, "updatedDate")); c != 0 {
				return c
			}
			return cmp.Compare(rateID(b), rateID(a))
		})
	}
	writes = pairWrites(batch, writes)
	if len(writes) > 0 {
		if _, err = db.Collection("userRates").BulkWrite(ctx, writes, options.BulkWrite().SetOrdered(true)); err != nil {
			return nil, err
		}
	}
	return users, writeRatingEdges(ctx, db, batch)
}
func RebuildPairRatings(ctx context.Context, db *mongo.Database, affected []string) error {
	c := db.Collection("userRates")
	scope := bson.M{"mode": bson.M{"$in": bson.A{"pair", "single"}}, "campaignId": nil}
	if affected != nil {
		if len(affected) == 0 {
			return nil
		}
		match := bson.M{"$in": affected}
		scope["relatedUserId"] = match
		scope["$or"] = bson.A{bson.M{"mode": "single", "ownerUserId": match}, bson.M{"mode": "pair", "secondaryRelatedUserId": match}}
	}
	pipeline := bson.A{
		bson.M{"$match": scope},
		bson.M{"$set": bson.M{"a": bson.M{"$cond": bson.A{bson.M{"$eq": bson.A{"$mode", "pair"}}, "$secondaryRelatedUserId", "$ownerUserId"}}}},
		bson.M{"$set": bson.M{"left": bson.M{"$min": bson.A{"$relatedUserId", "$a"}}, "right": bson.M{"$max": bson.A{"$relatedUserId", "$a"}}}},
		bson.M{"$sort": bson.D{{Key: "left", Value: 1}, {Key: "right", Value: 1}, {Key: "updatedDate", Value: -1}, {Key: "_id", Value: -1}}},
	}
	cursor, err := c.Aggregate(ctx, pipeline, options.Aggregate().SetAllowDiskUse(true))
	if err != nil {
		return err
	}
	defer cursor.Close(ctx)
	batch := map[pairKey][]bson.M{}
	flush := func() error {
		writes := pairWrites(batch, nil)
		clear(batch)
		if len(writes) == 0 {
			return nil
		}
		_, err := c.BulkWrite(ctx, writes)
		return err
	}
	for cursor.Next(ctx) {
		var row bson.M
		if err := cursor.Decode(&row); err != nil {
			return err
		}
		key := pairOf(row)
		if key.left == "" {
			continue
		}
		if len(batch) >= 250 && batch[key] == nil {
			if err := flush(); err != nil {
				return err
			}
		}
		batch[key] = append(batch[key], row)
	}
	if err = cursor.Err(); err != nil {
		return err
	}
	return flush()
}
