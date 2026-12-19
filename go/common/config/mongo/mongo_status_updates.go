package mongo

import (
	"context"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
)

// Apply the review to all copies, preserving draft, trash and deletion states.
func ApplyModeration(ctx context.Context, db *mongo.Database, collection, identity, id string, version any, status string) error {
	filter := bson.M{identity: id, "$or": bson.A{bson.M{"moderationVersion": bson.M{"$lte": version}}, bson.M{"moderationVersion": bson.M{"$exists": false}}}}
	fields := bson.M{"moderationStatus": bson.M{"$literal": status}, "moderationVersion": version}
	if status == "accepted" {
		fields["status"] = bson.M{"$cond": bson.A{bson.M{"$eq": bson.A{"$status", "B"}}, bson.M{"$ifNull": bson.A{"$moderationPreviousStatus", "$status"}}, "$status"}}
		fields["moderationPreviousStatus"] = "$$REMOVE"
	} else {
		protected := bson.M{"$in": bson.A{"$status", bson.A{"DR", "T", "D"}}}
		fields["moderationPreviousStatus"] = bson.M{"$cond": bson.A{protected, "$moderationPreviousStatus", bson.M{"$ifNull": bson.A{"$moderationPreviousStatus", "$status", "A"}}}}
		fields["status"] = bson.M{"$cond": bson.A{protected, "$status", "B"}}
	}
	_, err := db.Collection(collection).UpdateMany(ctx, filter, mongo.Pipeline{bson.D{{Key: "$set", Value: fields}}})
	return err
}
