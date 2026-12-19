package service

import (
	"context"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo"
)

func PurgeFeedback(ctx context.Context, db *mongo.Database, user string) error {
	return store.DeleteByAnyField(ctx, db, "userFeedback", user, "userId", "createdUser", "updatedUser")
}

func PurgeReports(ctx context.Context, db *mongo.Database, user string) error {
	return store.DeleteByAnyField(ctx, db, "userReports", user, "userId", "targetUserId", "createdUser", "updatedUser")
}

func PurgeFeedViews(ctx context.Context, db *mongo.Database, user string) error {
	return store.DeleteByAnyField(ctx, db, "photoFeedViews", user, "userId")
}

func PurgeShareTokens(ctx context.Context, db *mongo.Database, user string) error {
	return store.DeleteByAnyField(ctx, db, "shareTokens", user, "ownerUserId")
}
