package api

import (
	"context"
	"time"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
)

type InactivityOutcome struct {
	Status, DetailKey string
	Profile           bson.M
	NextDue           *time.Time
}

type AccountInactivity func(context.Context, *mongo.Database, bool, string, int, time.Time) (InactivityOutcome, error)
