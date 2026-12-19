package service

import (
	"context"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo"
)

func PurgePayerRecords(ctx context.Context, db *mongo.Database, user string) error {
	return store.DeleteByAnyField(ctx, db, "payments", user, "userId")
}
