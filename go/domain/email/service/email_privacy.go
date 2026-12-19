package service

import (
	"context"

	"go.mongodb.org/mongo-driver/v2/mongo"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
)

func PurgeDeliveryData(ctx context.Context, db *mongo.Database, user string) error {
	if err := store.DeleteByAnyField(ctx, db, "scheduledMessageTasks", user, "userId", "createdUser", "updatedUser"); err != nil {
		return err
	}
	if err := store.DeleteByAnyField(ctx, db, "scheduledMessageDeliveries", user, "userId", "createdUser"); err != nil {
		return err
	}
	if err := store.DeleteByAnyField(ctx, db, "scheduledMessageRuns", user, "createdUser", "updatedUser"); err != nil {
		return err
	}
	return store.DeleteByAnyField(ctx, db, "emailOutbox", user, "userId", "createdUser", "updatedUser")
}

func AnonymizeAuthors(ctx context.Context, db *mongo.Database, user string) error {
	for _, collection := range []string{"emailTemplates", "emailCampaignRules"} {
		if err := store.Anonymize(ctx, db, collection, user, "createdUser", "updatedUser"); err != nil {
			return err
		}
	}
	return nil
}
