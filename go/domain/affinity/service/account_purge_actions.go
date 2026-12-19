package service

import (
	"context"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo"
)

func PurgeEdges(ctx context.Context, db *mongo.Database, user string) error {
	return store.DeleteByAnyField(ctx, db, "userAffinityEdges", user, "leftUserId", "rightUserId")
}

func PurgeTasks(ctx context.Context, db *mongo.Database, user string) error {
	if err := store.DeleteByAnyField(ctx, db, "affinityRecomputeTasks", user, "targetId", "createdUser", "updatedUser"); err != nil {
		return err
	}
	return store.DeleteByAnyField(ctx, db, "affinityRecomputeTasks", "USER:"+user, "targetId")
}

func AnonymizeAuthors(ctx context.Context, db *mongo.Database, user string) error {
	return store.Anonymize(ctx, db, "affinityConfigs", user, "changedUser")
}
