package service

import (
	"context"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

func (s EventScheduler) projectCompletedEvents(ctx context.Context, db *mongo.Database, scope bson.M, now string, limit int64) (int, error) {
	projected, err := s.projectCompletedRounds(ctx, db, scope, now, limit)
	if err != nil {
		return 0, err
	}
	events := db.Collection("events")
	due := bson.M{"workspaceGroupId": scope, "mode": bson.M{"$ne": "Mingle"}, "friendshipsProjected": bson.M{"$ne": true}, "published": bson.M{"$ne": false}, "status": "A", "sourceId": bson.M{"$exists": true, "$nin": bson.A{"", nil}}, "endAtIso": bson.M{"$exists": true, "$nin": bson.A{"", nil}, "$lte": now}}
	rows, err := store.Find[bson.M](ctx, events, due, options.Find().SetSort(bson.D{{Key: "endAtIso", Value: 1}, {Key: "sourceId", Value: 1}}).SetLimit(limit).SetProjection(bson.M{"sourceId": 1, "title": 1, "endAtIso": 1}))
	if err != nil || len(rows) == 0 {
		return projected, err
	}
	var ids []string
	byID := map[string]bson.M{}
	for _, r := range rows {
		id := memberText(r, "sourceId")
		if byID[id] == nil {
			byID[id] = r
			ids = append(ids, id)
		}
	}
	ids = util.DistinctIDs(ids)
	members, err := store.Find[bson.M](ctx, db.Collection("activityMembers"), bson.M{"ownerType": "event", "ownerId": bson.M{"$in": ids}, "status": "accepted", "organizerOnly": bson.M{"$ne": true}}, options.Find().SetProjection(bson.M{"ownerId": 1, "userId": 1}))
	if err != nil {
		return 0, err
	}
	participants := map[string][]string{}
	for _, m := range members {
		id := memberText(m, "ownerId")
		participants[id] = append(participants[id], memberText(m, "userId"))
	}
	for _, id := range ids {
		event := byID[id]
		ended := memberText(event, "endAtIso")
		if err := s.Meetings(ctx, db, id, memberText(event, "title"), ended, [][]string{participants[id]}); err != nil {
			return 0, err
		}
		// Only acknowledge the exact occurrence after all of its meeting writes are durable.
		_, err := events.UpdateMany(ctx, bson.M{"sourceId": id, "endAtIso": ended, "workspaceGroupId": scope}, bson.M{"$set": bson.M{"friendshipsProjected": true}})
		if err != nil {
			return 0, err
		}
		projected++
	}
	return projected, nil
}
func (s EventScheduler) projectCompletedRounds(ctx context.Context, db *mongo.Database, scope bson.M, now string, limit int64) (int, error) {
	pipeline := bson.A{bson.M{"$match": bson.M{"status": "COMPLETED", "meetingsProjected": bson.M{"$ne": true}, "completedAtIso": bson.M{"$lte": now}}}}
	pipeline = append(pipeline, eventOwnerFilter("eventId", scope)...)
	pipeline = append(pipeline, bson.M{"$sort": bson.D{{Key: "completedAtIso", Value: 1}, {Key: "eventId", Value: 1}, {Key: "roundNumber", Value: 1}}}, bson.M{"$limit": limit})
	rounds := db.Collection(mingleRounds)
	cursor, err := rounds.Aggregate(ctx, pipeline)
	if err != nil {
		return 0, err
	}
	var rows []bson.M
	if err := cursor.All(ctx, &rows); err != nil || len(rows) == 0 {
		return 0, err
	}
	ids := []string{}
	for _, r := range rows {
		ids = append(ids, memberText(r, "eventId"))
	}
	events, err := store.Find[bson.M](ctx, db.Collection("events"), bson.M{"mode": "Mingle", "sourceId": bson.M{"$in": util.DistinctIDs(ids)}, "workspaceGroupId": scope}, options.Find().SetProjection(bson.M{"sourceId": 1, "title": 1}))
	if err != nil {
		return 0, err
	}
	titles := map[string]string{}
	for _, event := range events {
		id := memberText(event, "sourceId")
		if _, ok := titles[id]; !ok {
			titles[id] = memberText(event, "title")
		}
	}
	count := 0
	for _, round := range rows {
		id, stamp := memberText(round, "eventId"), memberText(round, "completedAtIso")
		title, ok := titles[id]
		if !ok {
			continue
		}
		var groups [][]string
		for _, table := range storedTables(round) {
			groups = append(groups, table.Members)
		}
		if err := s.Meetings(ctx, db, id, title, stamp, groups); err != nil {
			return 0, err
		}
		if _, err := rounds.UpdateOne(ctx, bson.M{"_id": round["_id"], "completedAtIso": stamp}, bson.M{"$set": bson.M{"meetingsProjected": true}}); err != nil {
			return 0, err
		}
		count++
	}
	return count, nil
}
