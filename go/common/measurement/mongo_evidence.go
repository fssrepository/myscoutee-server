package measurement

import (
	"cmp"
	"context"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

const BatchSize = 1000

type Evidence struct {
	User   string `bson:"userId"`
	At     string `bson:"occurredAt"`
	Action string `bson:"actionType"`
	Source string `bson:"sourceId"`
	Event  string `bson:"eventId"`
}

func (e Evidence) Before(b Evidence) bool {
	return cmp.Or(cmp.Compare(e.User, b.User), cmp.Compare(e.At, b.At), cmp.Compare(e.Action, b.Action), cmp.Compare(e.Source, b.Source)) < 0
}

type Source struct {
	Collection    string
	Filter        bson.M
	User, Action  string
	Timestamp, ID any
}

func (s Source) Open(ctx context.Context, db *mongo.Database) (*mongo.Cursor, error) {
	fields := bson.M{"_id": 0, "userId": s.User, "actionType": s.Action, "occurredAt": s.Timestamp, "sourceId": s.ID}
	if s.Action == "verified-attendance" {
		fields["eventId"] = 1
	}
	return db.Collection(s.Collection).Aggregate(ctx, mongo.Pipeline{
		{{Key: "$match", Value: s.Filter}}, {{Key: "$project", Value: fields}},
		{{Key: "$sort", Value: bson.D{{Key: "userId", Value: 1}, {Key: "occurredAt", Value: 1}, {Key: "actionType", Value: 1}, {Key: "sourceId", Value: 1}}}},
	}, options.Aggregate().SetAllowDiskUse(true).SetBatchSize(BatchSize))
}
