package service

import (
	"context"
	"errors"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

type ProjectionSignal struct {
	Producer  string           `json:"producer"`
	Revisions map[string]int64 `json:"revisions"`
}

// Receiving an older delivery after a timeout must not roll back a newer revision.
func SignalProjectionInputs(ctx context.Context, db *mongo.Database, signal ProjectionSignal) error {
	switch signal.Producer {
	case "affinity", "events", "notifications":
	default:
		return errors.New("unknown projection producer")
	}
	fields := bson.M{}
	for input, revision := range signal.Revisions {
		if revision < 1 {
			return errors.New("invalid projection revision")
		}
		switch input {
		case "DERIVED":
			fields["derivedRevision"] = revision
		case "QUEUES":
			fields["queuesRevision"] = revision
		default:
			return errors.New("unknown projection input")
		}
	}
	if len(fields) == 0 {
		return errors.New("empty projection signal")
	}
	_, err := db.Collection("adminWorkerSignals").UpdateOne(ctx, bson.M{"_id": signal.Producer}, bson.M{"$max": fields}, options.UpdateOne().SetUpsert(true))
	return err
}
