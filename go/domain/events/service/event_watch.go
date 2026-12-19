package service

import (
	"context"
	"slices"
	"strings"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

const subscriptions = "eventWatchSubscriptions"

func EnsureWatchIndexes(ctx context.Context, db *mongo.Database) error {
	_, err := db.Collection(subscriptions).Indexes().CreateMany(ctx, []mongo.IndexModel{
		{Keys: bson.D{{Key: "userId", Value: 1}, {Key: "eventId", Value: 1}}, Options: options.Index().SetName("event_watch_user_event").SetUnique(true)},
		{Keys: bson.D{{Key: "userId", Value: 1}, {Key: "updatedDate", Value: -1}}, Options: options.Index().SetName("event_watch_user_updated")},
		{Keys: bson.D{{Key: "eventId", Value: 1}, {Key: "updatedDate", Value: -1}}, Options: options.Index().SetName("event_watch_event_updated")},
		{Keys: bson.D{{Key: "syncKey", Value: 1}}, Options: options.Index().SetName("event_watch_sync_key").SetUnique(true).SetSparse(true)},
	})
	return err
}

// Watching prioritizes the creator's copy even when a participant's copy is still active.
func watchEvents(ctx context.Context, db *mongo.Database, ids []string) (map[string]bson.M, error) {
	best := make(map[string]bson.M)
	if len(ids) == 0 {
		return best, nil
	}
	rows, err := store.Find[bson.M](ctx, db.Collection("events"), bson.M{"sourceId": bson.M{"$in": ids}}, options.Find().SetProjection(bson.M{
		"sourceId": 1, "workspaceGroupId": 1, "ownerUserId": 1, "creatorUserId": 1, "parentEventId": 1, "generated": 1, "status": 1, "visibility": 1,
		"acceptedMemberUserIds": 1, "acceptedMembers": 1, "capacityTotal": 1, "full": 1, "slotsEnabled": 1, "upcomingSlots.capacityTotal": 1,
		"upcomingSlots.acceptedMembers": 1, "title": 1, "imageUrl": 1,
	}))
	if err != nil {
		return nil, err
	}
	scores := map[string]int{}
	for _, event := range rows {
		id := memberText(event, "sourceId")
		if id == "" || event["generated"] == true || memberText(event, "parentEventId") != "" {
			continue
		}
		score := 0
		if memberText(event, "ownerUserId") == memberText(event, "creatorUserId") {
			score += 100
		}
		if StoredStatus(event) == "A" {
			score += 10
		}
		if best[id] == nil || scores[id] < score {
			best[id], scores[id] = event, score
		}
	}
	return best, nil
}

func watchMember(event bson.M, uid string) bool {
	return uid != "" && (memberText(event, "creatorUserId") == uid || memberText(event, "ownerUserId") == uid || slices.Contains(accounts.ProfileStrings(event["acceptedMemberUserIds"]), uid))
}

func watchVisible(ctx context.Context, db *mongo.Database, event bson.M, uid string) (bool, error) {
	if uid == "" || StoredStatus(event) != "A" {
		return false, nil
	}
	switch memberText(event, "visibility") {
	case "Invitation only":
		return false, nil
	case "Friends only":
		return (accounts.FriendshipFacts{DB: db}).PairExists(ctx, memberText(event, "creatorUserId"), uid)
	}
	return true, nil
}

func watchAvailability(event bson.M) (bool, int) {
	available := func(row bson.M) int {
		return max(0, accounts.Count(row["capacityTotal"])-accounts.Count(row["acceptedMembers"]))
	}
	if event["slotsEnabled"] == true && event["generated"] != true {
		slots, _ := event["upcomingSlots"].(bson.A)
		places := 0
		for _, v := range slots {
			slot, _ := v.(bson.M)
			places += available(slot)
		}
		return slotParentFull(slots), places
	}
	if event["full"] == true {
		return true, 0
	}
	places := available(event)
	return accounts.Count(event["capacityTotal"]) > 0 && places == 0, places
}

func WatchEvent(ctx context.Context, db *mongo.Database, user bson.M, id string, watch bool) (bson.M, int) {
	uid := memberText(user, "userId")
	id = strings.TrimSpace(id)
	if uid == "" {
		return nil, 401
	}
	if id == "" {
		return nil, 400
	}
	filter := bson.M{"userId": uid, "eventId": id}
	c := db.Collection(subscriptions)
	if watch {
		events, err := watchEvents(ctx, db, []string{id})
		if err != nil {
			return nil, 503
		}
		event := events[id]
		if event == nil || StoredStatus(event) != "A" || memberText(event, "workspaceGroupId") != memberText(user, "workspaceGroupId") {
			return nil, 404
		}
		if !watchMember(event, uid) {
			ok, err := watchVisible(ctx, db, event, uid)
			if err != nil {
				return nil, 503
			}
			if !ok {
				return nil, 404
			}
			full, capacity := watchAvailability(event)
			now := util.ISO(time.Now().UTC())
			result, err := c.UpdateOne(ctx, filter, bson.M{"$setOnInsert": bson.M{
				"_id": bson.NewObjectID(), "syncKey": util.UUID(), "createdDate": now, "createdUser": uid, "updatedDate": now, "updatedUser": uid,
				"lastObservedFull": full, "lastObservedAvailableCapacity": capacity,
			}}, options.UpdateOne().SetUpsert(true))
			if err != nil {
				return nil, 503
			}
			return bson.M{"sourceId": id, "watched": true, "changed": result.UpsertedCount > 0}, 200
		}
	}
	result, err := c.DeleteOne(ctx, filter)
	if err != nil {
		return nil, 503
	}
	return bson.M{"sourceId": id, "watched": false, "changed": result.DeletedCount > 0}, 200
}

// Participants receive their own lifecycle notification, even if they also watch the event.
func WatchlistAudience(ctx context.Context, db *mongo.Database, event, snapshot bson.M, actor string) ([]string, error) {
	id := memberText(event, "sourceId")
	if id == "" || GeneratedSlot(event) || strings.EqualFold(memberText(event, "eventType"), "tournament-room") || StoredStatus(event) != "A" {
		return nil, nil
	}
	tracked := map[string]bool{actor: true}
	for _, key := range []string{"acceptedMemberUserIds", "pendingMemberUserIds", "invitedMemberUserIds", "pendingRequestMemberUserIds"} {
		ids, _ := snapshot[key].([]string)
		for _, uid := range ids {
			tracked[uid] = true
		}
	}
	rows, err := store.Find[bson.M](ctx, db.Collection(subscriptions), bson.M{"eventId": id}, options.Find().SetProjection(bson.M{"userId": 1}))
	if err != nil {
		return nil, err
	}
	audience := []string{}
	for _, row := range rows {
		uid := memberText(row, "userId")
		if uid == "" || tracked[uid] {
			continue
		}
		tracked[uid] = true
		visible, err := watchVisible(ctx, db, event, uid)
		if err != nil {
			return nil, err
		}
		if visible {
			audience = append(audience, uid)
		}
	}
	return audience, nil
}
