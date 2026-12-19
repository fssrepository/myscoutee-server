package measurement

import (
	"context"
	"github.com/fssrepository/myscoutee-server/go/common/measurement"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

func Attendance(window bson.M) measurement.Source {
	return measurement.Source{
		Collection: "feedbackStates", Filter: bson.M{"removed": bson.M{"$ne": true}, "submittedAtIso": window},
		User: "$viewerUserId", Action: "verified-attendance", Timestamp: "$submittedAtIso", ID: bson.M{"$concat": bson.A{"attendance:", "$eventId"}},
	}
}

// Only verify pairs present in this batch, even for an event with many members.
func Verified(ctx context.Context, db *mongo.Database, batch []measurement.Evidence) (map[[2]string]bool, error) {
	pairs := map[[2]string]bool{}
	events, users := []string{}, []string{}
	for _, e := range batch {
		if e.Action == "verified-attendance" && e.Event != "" {
			pairs[[2]string{e.Event, e.User}] = false
			events = append(events, e.Event)
			users = append(users, e.User)
		}
	}
	if len(events) == 0 {
		return pairs, nil
	}
	cur, err := db.Collection("activityMembers").Find(ctx, bson.M{"ownerType": "event", "ownerId": bson.M{"$in": events}, "userId": bson.M{"$in": users}, "status": "accepted"}, options.Find().SetProjection(bson.M{"_id": 0, "ownerId": 1, "userId": 1}))
	if err != nil {
		return nil, err
	}
	defer cur.Close(ctx)
	for cur.Next(ctx) {
		event, _ := cur.Current.Lookup("ownerId").StringValueOK()
		user, _ := cur.Current.Lookup("userId").StringValueOK()
		k := [2]string{event, user}
		if _, ok := pairs[k]; ok {
			pairs[k] = true
		}
	}
	return pairs, cur.Err()
}
