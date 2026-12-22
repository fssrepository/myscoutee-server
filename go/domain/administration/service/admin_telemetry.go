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

func (signal ProjectionSignal) Valid() bool {
	switch signal.Producer {
	case "affinity", "events", "notifications":
	default:
		return false
	}
	for input, revision := range signal.Revisions {
		if revision < 1 || input != "DERIVED" && input != "QUEUES" {
			return false
		}
	}
	return len(signal.Revisions) > 0
}

// Receiving an older delivery after a timeout must not roll back a newer revision.
func SignalProjectionInputs(ctx context.Context, db *mongo.Database, signal ProjectionSignal) error {
	if !signal.Valid() {
		return errors.New("invalid projection signal")
	}
	fields := bson.M{}
	for input, revision := range signal.Revisions {
		if input == "DERIVED" {
			fields["derivedRevision"] = revision
		} else {
			fields["queuesRevision"] = revision
		}
	}
	_, err := db.Collection("adminWorkerSignals").UpdateOne(ctx, bson.M{"_id": signal.Producer}, bson.M{"$max": fields}, options.UpdateOne().SetUpsert(true))
	return err
}
