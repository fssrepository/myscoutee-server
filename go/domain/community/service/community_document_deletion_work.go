package service

import (
	"context"
	"slices"
	"time"

	changes "github.com/fssrepository/myscoutee-base/server/go/common/config/mongo"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	media "github.com/fssrepository/myscoutee-base/server/go/domain/media/service"
	groups "github.com/fssrepository/myscoutee-server/go/domain/groups/api"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

func WatchDocumentDeletion(stream *changes.Changes, processor media.MediaDeletionProcessor) {
	stream.Watch(changes.Subscription{Name: "community-document-deletion", Collections: []string{announcements}, Fields: []string{"pendingDocumentDeletes"}, Run: func(ctx context.Context) (time.Time, error) {
		return DrainDocuments(ctx, processor)
	}})
}
func DrainDocuments(ctx context.Context, processor media.MediaDeletionProcessor) (time.Time, error) {
	db := processor.DB
	c := db.Collection(announcements)
	filter := bson.M{"documentCleanupPending": true}
	rows, err := store.Find[bson.M](ctx, c, filter, options.Find().SetProjection(bson.M{"pendingDocumentDeletes": 1}).SetLimit(3))
	if err != nil || len(rows) == 0 {
		return time.Time{}, err
	}
	var ids bson.A
	var refs []string
	for _, row := range rows {
		ids = append(ids, row["_id"])
		for _, v := range accounts.ProfileStrings(row["pendingDocumentDeletes"]) {
			if len(refs) == 32 {
				break
			}
			if !slices.Contains(refs, v) {
				refs = append(refs, v)
			}
		}
	}
	selected := bson.M{"_id": bson.M{"$in": ids}}
	if len(refs) > 0 {
		retained := map[string]bool{}
		for _, col := range []string{announcements, "campaigns"} {
			var found []string
			if err := db.Collection(col).Distinct(ctx, "attachments.url", bson.M{"attachments.url": bson.M{"$in": refs}}).Decode(&found); err != nil {
				return time.Time{}, err
			}
			for _, v := range found {
				retained[v] = true
			}
		}
		var removed []string
		for _, v := range refs {
			if !retained[v] {
				removed = append(removed, v)
			}
		}
		if len(removed) > 0 {
			if err := processor.Enqueue(ctx, &groups.BaseIDs[1], removed); err != nil {
				return time.Time{}, err
			}
		}
		// An interrupted handoff is safe to replay because the deletion key is stable.
		if _, err = c.UpdateMany(ctx, selected, bson.M{"$pullAll": bson.M{"pendingDocumentDeletes": refs}}); err != nil {
			return time.Time{}, err
		}
	}
	selected["pendingDocumentDeletes.0"] = bson.M{"$exists": false}
	if _, err = c.UpdateMany(ctx, selected, bson.M{"$unset": bson.M{"pendingDocumentDeletes": "", "documentCleanupPending": ""}}); err != nil {
		return time.Time{}, err
	}
	err = c.FindOne(ctx, filter, options.FindOne().SetProjection(bson.M{"_id": 1})).Err()
	if err == mongo.ErrNoDocuments {
		return time.Time{}, nil
	}
	return time.Now().Add(10 * time.Second), err
}
