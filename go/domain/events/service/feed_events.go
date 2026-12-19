package service

import (
	"cmp"
	"context"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	media "github.com/fssrepository/myscoutee-base/server/go/domain/media/dto"
	content "github.com/fssrepository/myscoutee-server/go/domain/content/dto"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"slices"
	"strings"
)

// An upload needs only its referenced events. Do not fetch checkout, chat or full roster data.
func FeedEventOptions(ctx context.Context, db *mongo.Database, user bson.M, ids []string) ([]content.FeedEventOption, error) {
	filter := bson.M{"workspaceGroupId": user["workspaceGroupId"], "status": "A", "generated": bson.M{"$ne": true}}
	if ids != nil {
		filter["sourceId"] = bson.M{"$in": ids}
	}
	fields := bson.M{"sourceId": 1, "activity": 1, "startAtIso": 1, "visibility": 1, "status": 1, "eventType": 1, "generated": 1, "parentEventId": 1, "admins": 1, "creatorUserId": 1, "creatorName": 1, "title": 1, "imageUrl": 1, "location": 1}
	rows, err := store.Find[bson.M](ctx, db.Collection("events"), filter, options.Find().SetProjection(fields))
	if err != nil {
		return nil, err
	}
	viewer := newEventList(user, EventListReads{})
	var friends map[string]bool
	preferred := map[string]bson.M{}
	for _, e := range rows {
		id := listSource(e)
		if id == "" || !rootEvent(e) {
			continue
		}
		visibility := memberText(e, "visibility")
		if (visibility == "Invitation only" || visibility == "Friends only") && !viewer.admin(e) {
			if viewer.Membership == nil {
				if err := viewer.loadMembershipFor(ctx, db, true, ids); err != nil {
					return nil, err
				}
			}
			if viewer.Membership[id] == "" {
				if visibility == "Invitation only" {
					continue
				}
				if friends == nil {
					friends, err = (accounts.FriendshipFacts{DB: db}).LoadFriendIDs(ctx, viewer.uid)
					if err != nil {
						return nil, err
					}
				}
				if !visibleInList(e, friends) {
					continue
				}
			}
		}
		if old := preferred[id]; old == nil || accounts.Count(e["activity"]) >= accounts.Count(old["activity"]) {
			preferred[id] = e
		}
	}
	out := make([]content.FeedEventOption, 0, len(preferred))
	for id, e := range preferred {
		event := media.ImageEventReference{ID: id, Title: memberText(e, "title"), OrganizerID: memberText(e, "creatorUserId"), OrganizerName: memberText(e, "creatorName"), Location: memberText(e, "location")}
		out = append(out, content.FeedEventOption{Event: event, ImageURL: memberText(e, "imageUrl"), StartAtISO: memberText(e, "startAtIso")})
	}
	if ids == nil {
		slices.SortFunc(out, func(a, b content.FeedEventOption) int {
			return cmp.Or(strings.Compare(b.StartAtISO, a.StartAtISO), strings.Compare(a.Event.ID, b.Event.ID))
		})
	}
	return out, nil
}
