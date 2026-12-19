package service

import (
	"context"
	"errors"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"strings"
)

// A delayed event or asset projection must never hide a more recent restoration.
func ProjectAttachment(ctx context.Context, db *mongo.Database, kind, id string, revision int64, available bool, reason string) error {
	if (kind != "event" && kind != "asset") || strings.TrimSpace(id) == "" || revision < 0 {
		return errors.New("invalid attachment projection")
	}
	filter := bson.M{"attachments": bson.M{"$elemMatch": bson.M{"type": kind, "entityId": id}}}
	element := bson.M{"attachment.type": kind, "attachment.entityId": id, "$or": bson.A{
		bson.M{"attachment.lifecycleRevision": bson.M{"$exists": false}}, bson.M{"attachment.lifecycleRevision": bson.M{"$lte": revision}}}}
	status := "available"
	var unavailable any
	if !available {
		status = "unavailable"
		unavailable = strings.TrimSpace(reason)
	}
	fields := bson.M{"attachments.$[attachment].status": status, "attachments.$[attachment].unavailableReason": unavailable, "attachments.$[attachment].lifecycleRevision": revision}
	_, err := db.Collection("chatMessages").UpdateMany(ctx, filter, bson.M{"$set": fields}, options.UpdateMany().SetArrayFilters([]any{element}))
	return err
}
