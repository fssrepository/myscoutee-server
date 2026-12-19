package service

import (
	"context"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

type MinglePublication struct {
	ID       any    `bson:"_id"`
	EventID  string `bson:"eventId"`
	Revision int32  `bson:"revision"`
	Owner    string `bson:"-"`
}

func unpublishedMingle() bson.M { return bson.M{"status": "COMPLETED", "encountersPublished": false} }

func HasPendingPublication(ctx context.Context, db *mongo.Database) (bool, error) {
	err := db.Collection(mingleSessions).FindOne(ctx, unpublishedMingle(), options.FindOne().SetProjection(bson.M{"_id": 1})).Err()
	if err == mongo.ErrNoDocuments {
		return false, nil
	}
	return err == nil, err
}

func PendingPublication(ctx context.Context, db *mongo.Database, group *string, routing jobs.Routing) ([]MinglePublication, error) {
	scope, err := eventOwned(ctx, db, group, routing, "eventId")
	if err != nil {
		return nil, err
	}
	pipeline := bson.A{bson.M{"$match": unpublishedMingle()}, bson.M{"$sort": bson.M{"updatedAtIso": 1}}}
	pipeline = append(pipeline, scope...)
	pipeline = append(pipeline, bson.M{"$limit": 20}, bson.M{"$project": bson.M{"eventId": 1, "revision": 1}})
	cursor, err := db.Collection(mingleSessions).Aggregate(ctx, pipeline)
	if err != nil {
		return nil, err
	}
	defer cursor.Close(ctx)
	var rows []MinglePublication
	if err = cursor.All(ctx, &rows); err != nil {
		return nil, err
	}
	return rows, nil
}

func PublicationOwners(ctx context.Context, db *mongo.Database, sessions []MinglePublication) error {
	ids := make([]string, 0, len(sessions))
	for _, s := range sessions {
		ids = append(ids, s.EventID)
	}
	rows, err := ChatNavigationEvents(ctx, db, ids)
	if err != nil {
		return err
	}
	owners := map[string]string{}
	for _, r := range rows {
		id, uid := memberText(r, "sourceId"), memberText(r, "ownerUserId")
		if owners[id] == "" && ticketAdmin(r, uid) {
			owners[id] = uid
		}
	}
	for i := range sessions {
		sessions[i].Owner = owners[sessions[i].EventID]
	}
	return nil
}

func (s MinglePublication) Acknowledge(ctx context.Context, db *mongo.Database) error {
	filter := unpublishedMingle()
	filter["_id"], filter["revision"] = s.ID, s.Revision
	_, err := db.Collection(mingleSessions).UpdateOne(ctx, filter, bson.M{"$set": bson.M{"encountersPublished": true}, "$inc": bson.M{"documentVersion": int64(1)}})
	return err
}
