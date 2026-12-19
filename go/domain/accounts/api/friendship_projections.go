package api

import (
	"context"
	chat "github.com/fssrepository/myscoutee-base/server/go/domain/chat/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

type Meeting struct {
	Left, Right, EventID, EventName string
	ProjectedAtMS                   int64
}

func ProjectMeetings(ctx context.Context, db *mongo.Database, meetings []Meeting) error {
	if len(meetings) == 0 {
		return nil
	}
	writes := make([]mongo.WriteModel, 0, len(meetings))
	for _, m := range meetings {
		date := bson.DateTime(m.ProjectedAtMS)
		boundary := func(key, op string) bson.M {
			return bson.M{"$or": bson.A{bson.M{"$eq": bson.A{bson.M{"$ifNull": bson.A{"$" + key, false}}, false}}, bson.M{op: bson.A{date, "$" + key}}}}
		}
		earlier, later := boundary("friendsSince", "$lt"), boundary("lastMetAt", "$gt")
		values := bson.M{"leftUserId": bson.M{"$literal": m.Left}, "rightUserId": bson.M{"$literal": m.Right}}
		set := func(key string, value any, condition bson.M) {
			values[key] = bson.M{"$cond": bson.A{condition, bson.M{"$literal": value}, "$" + key}}
		}
		set("friendsSince", date, earlier)
		set("firstEventId", m.EventID, earlier)
		set("lastMetAt", date, later)
		set("lastEventId", m.EventID, later)
		set("lastEventName", m.EventName, later)
		writes = append(writes, mongo.NewUpdateOneModel().SetFilter(bson.M{"_id": chat.PairID(m.Left, m.Right)}).SetUpdate(bson.A{bson.M{"$set": values}}).SetUpsert(true))
	}
	_, err := db.Collection("userFriendships").BulkWrite(ctx, writes, options.BulkWrite().SetOrdered(false))
	return err
}
