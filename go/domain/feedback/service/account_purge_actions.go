package service

import (
	"context"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo"
)

func PurgeFeedback(ctx context.Context, db *mongo.Database, user string) error {
	if err := store.DeleteByAnyField(ctx, db, "feedbackAnswers", user, "viewerUserId", "targetUserId", "createdUser", "updatedUser"); err != nil {
		return err
	}
	return store.DeleteByAnyField(ctx, db, "feedbackStates", user, "viewerUserId", "createdUser", "updatedUser")
}
