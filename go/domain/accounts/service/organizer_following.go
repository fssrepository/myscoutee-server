package service

import (
	"context"
	"fmt"
	"slices"
	"strings"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-server/go/domain/accounts/api"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

func ChangeFollowing(ctx context.Context, db *mongo.Database, uid, organizer string, follow bool) (bson.M, int) {
	if strings.TrimSpace(organizer) == "" || uid == organizer {
		return nil, 400
	}
	if follow {
		err := db.Collection("users").FindOne(ctx, bson.M{"userId": organizer, "profileStatus": bson.M{"$nin": bson.A{"deleted", "blocked", "inactive", "onboarding"}}}, options.FindOne().SetProjection(bson.M{"_id": 1})).Err()
		if err == mongo.ErrNoDocuments {
			return nil, 404
		}
		if err != nil {
			return nil, 503
		}
	}
	return updateFollowing(ctx, db, uid, organizer, follow)
}

func calculateFollowing(ctx context.Context, db *mongo.Database, viewer string, ids []string, now time.Time) (bson.D, error) {
	sources := map[string]bool{}
	var expiry *time.Time
	if len(ids) > 0 {
		friends, err := (accounts.FriendshipFacts{DB: db}).LoadFriendIDs(ctx, viewer)
		if err != nil {
			return nil, err
		}
		rows, err := db.Collection("events").Find(ctx, bson.M{"creatorUserId": bson.M{"$in": ids}, "status": "A", "generated": bson.M{"$ne": true}}, options.Find().SetProjection(bson.M{"creatorUserId": 1, "sourceId": 1, "status": 1, "eventType": 1, "parentEventId": 1, "visibility": 1, "startAtIso": 1, "endAtIso": 1}))
		if err != nil {
			return nil, err
		}
		defer rows.Close(ctx)
		for rows.Next(ctx) {
			var event bson.M
			if err = rows.Decode(&event); err != nil {
				return nil, err
			}
			if end := api.FollowingBoundary(event, viewer, friends, now); end != nil {
				sources[text(event, "sourceId")] = true
				if expiry == nil || end.Before(*expiry) {
					expiry = end
				}
			}
		}
		if rows.Err() != nil {
			return nil, rows.Err()
		}
	}
	var next any
	if expiry != nil {
		next = util.ISO(*expiry)
	}
	return bson.D{{Key: "organizerIds", Value: ids}, {Key: "eventCount", Value: len(sources)}, {Key: "nextExpiryAtIso", Value: next}}, nil
}

func updateFollowing(ctx context.Context, db *mongo.Database, uid, organizer string, follow bool) (bson.M, int) {
	users := db.Collection("users")
	for range 5 {
		// Compare the stored BSON in its original field order so concurrent changes cannot be overwritten.
		var row struct {
			Following bson.Raw `bson:"following"`
		}
		err := users.FindOne(ctx, bson.M{"userId": uid}, options.FindOne().SetProjection(bson.M{"following": 1})).Decode(&row)
		if err == mongo.ErrNoDocuments {
			return nil, 404
		}
		if err != nil {
			return nil, 503
		}
		var prior struct {
			IDs   []string `bson:"organizerIds"`
			Count int      `bson:"eventCount"`
		}
		filter := bson.M{"userId": uid, "following": nil}
		if len(row.Following) > 0 {
			if bson.Unmarshal(row.Following, &prior) != nil {
				return nil, 503
			}
			filter["following"] = row.Following
		}
		ids := util.DistinctIDs(prior.IDs)
		if organizer != "" {
			if follow && !slices.Contains(ids, organizer) {
				ids = append(ids, organizer)
			}
			if !follow {
				ids = slices.DeleteFunc(ids, func(id string) bool { return id == organizer })
			}
		}
		next, err := calculateFollowing(ctx, db, uid, ids, time.Now())
		if err != nil {
			return nil, 503
		}
		update, err := users.UpdateOne(ctx, filter, bson.M{"$set": bson.M{"following": next}})
		if err != nil {
			return nil, 503
		}
		if update.MatchedCount > 0 {
			response := bson.M{}
			for _, element := range next {
				response[element.Key] = element.Value
			}
			response["eventCountDelta"] = response["eventCount"].(int) - prior.Count
			return response, 200
		}
	}
	return nil, 409
}

func RefreshForOrganizers(ctx context.Context, db *mongo.Database, ids []string) error {
	ids = util.DistinctIDs(ids)
	if len(ids) == 0 {
		return nil
	}
	rows, err := store.Find[bson.M](ctx, db.Collection("users"), bson.M{"following.organizerIds": bson.M{"$in": ids}}, options.Find().SetProjection(bson.M{"userId": 1}))
	if err != nil {
		return err
	}
	for _, u := range rows {
		if _, code := updateFollowing(ctx, db, text(u, "userId"), "", false); code != 200 {
			return fmt.Errorf("refresh organizer counts: status %d", code)
		}
	}
	return nil
}

func FollowedMembers(ctx context.Context, db *mongo.Database, user bson.M) ([]bson.M, error) {
	ids := accounts.ProfileStrings(doc(user["following"])["organizerIds"])
	out := []bson.M{}
	if len(ids) == 0 {
		return out, nil
	}
	rows, err := store.Find[bson.M](ctx, db.Collection("users"), bson.M{"userId": bson.M{"$in": ids}}, options.Find().SetProjection(bson.M{"userId": 1, "name": 1, "initials": 1, "gender": 1, "city": 1, "images": 1}))
	if err != nil {
		return nil, err
	}
	slices.SortStableFunc(rows, func(a, b bson.M) int {
		if a["name"] == nil && b["name"] != nil {
			return 1
		}
		if a["name"] != nil && b["name"] == nil {
			return -1
		}
		return strings.Compare(strings.ToLower(text(a, "name")), strings.ToLower(text(b, "name")))
	})
	for _, row := range rows {
		var image any
		if values, ok := row["images"].(bson.A); ok && len(values) > 0 {
			image = values[0]
		}
		out = append(out, bson.M{"id": row["userId"], "userId": row["userId"], "name": row["name"], "initials": row["initials"], "gender": row["gender"], "city": row["city"], "avatarUrl": image, "role": "Member", "status": "accepted"})
	}
	return out, nil
}

func RefreshForViewers(ctx context.Context, db *mongo.Database, ids []string) error {
	for _, id := range util.DistinctIDs(ids) {
		if _, code := updateFollowing(ctx, db, id, "", false); code != 200 {
			return fmt.Errorf("refresh followed events: status %d", code)
		}
	}
	return nil
}
