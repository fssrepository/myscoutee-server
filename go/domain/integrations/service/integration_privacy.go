package service

import (
	"context"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
)

type ParticipantRecords struct{}

func (ParticipantRecords) RemoveParticipantInvites(ctx context.Context, db *mongo.Database, user string) error {
	return store.DeleteByAnyField(ctx, db, "integrationParticipantInvites", user, "ownerUserId", "claimedUserId")
}

func (ParticipantRecords) RemoveExternalIDs(ctx context.Context, db *mongo.Database, user string) error {
	if err := store.DeleteByAnyField(ctx, db, "integrationExternalIds", user, "ownerUserId"); err != nil {
		return err
	}
	_, err := db.Collection("integrationExternalIds").DeleteMany(ctx, bson.M{"resourceType": "participant", "internalId": user})
	return err
}
