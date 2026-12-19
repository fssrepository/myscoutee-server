package repository

import (
	"context"
	"errors"
	"regexp"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
)

var feedbackReceiptID = regexp.MustCompile("^[a-f0-9]{32}$")

// Record the receipt in the same write as the counts. A restarted worker can
// replay the change even if only some of the accounts were updated.
func ApplyFeedbackReceipt(ctx context.Context, db *mongo.Database, change bson.M) error {
	id, _ := change["id"].(string)
	deltas, ok := change["deltas"].(bson.M)
	if !feedbackReceiptID.MatchString(id) || !ok {
		return errors.New("invalid feedback counter receipt")
	}
	marker := "feedbackCounterReceipts." + id
	for user, value := range deltas {
		delta, ok := value.(bson.M)
		if !ok {
			return errors.New("invalid feedback counter delta")
		}
		counts := bson.M{}
		for _, k := range []string{"ownEvents", "pending", "feedbacked", "removed"} {
			amount := delta[k]
			if amount == nil {
				amount = int32(0)
			}
			switch amount.(type) {
			case int32, int64, int:
			default:
				return errors.New("invalid feedback increment")
			}
			previous := bson.M{"$ifNull": bson.A{"$activities.feedbackCounts." + k, 0}}
			counts[k] = bson.M{"$max": bson.A{0, bson.M{"$add": bson.A{previous, amount}}}}
		}
		activities := bson.M{"$mergeObjects": bson.A{"$activities", bson.M{"feedbackCounts": counts}}}
		total := bson.M{"$add": bson.A{"$activities.feedbackCounts.pending", "$activities.feedbackCounts.ownEvents", bson.M{"$ifNull": bson.A{"$menuCounters.feedback", 0}}}}
		_, err := db.Collection("users").UpdateOne(ctx, bson.M{"userId": user, marker: bson.M{"$ne": true}}, mongo.Pipeline{
			{{Key: "$set", Value: bson.M{"activities": activities}}},
			{{Key: "$set", Value: bson.M{"activities.feedback": total, marker: true}}},
		})
		if err != nil {
			return err
		}
	}
	return nil
}
