package service

import (
	"context"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"regexp"
	"strconv"
	"strings"
)

func groupPending(ctx context.Context, db *mongo.Database, parent, sub string, mingle bool) (int, error) {
	root, stage := regexp.QuoteMeta(parent), regexp.QuoteMeta(sub)
	pattern := "^" + root + ":(?:" + stage + ":|slot:.*:" + stage + ":)"
	filter := bson.M{"ownerId": bson.M{"$regex": "^" + root + "(?:$|:slot:)"}, "subEventId": sub, "status": bson.M{"$ne": "D"}}
	if mingle {
		pattern = "^" + root + ":mingle-round-[^:]+:table:"
		filter["subEventId"] = bson.M{"$regex": "^mingle-round-"}
	}
	members, err := db.Collection("activityMembers").CountDocuments(ctx, bson.M{"ownerType": "group", "ownerId": bson.M{"$regex": pattern}, "status": "pending"})
	if err != nil {
		return 0, err
	}
	rows, err := store.Find[bson.M](ctx, db.Collection("activitySubEventStageRuntime"), filter, options.Find().SetProjection(bson.M{"groupResourceMetricsByAssetOwnerId": 1}))
	if err != nil {
		return 0, err
	}
	pending := int(members)
	for _, row := range rows {
		for _, owners := range resourceMap(row, "groupResourceMetricsByAssetOwnerId") {
			byOwner, _ := owners.(bson.M)
			for _, metrics := range byOwner {
				byType, _ := metrics.(bson.M)
				for _, v := range byType {
					metric, _ := v.(bson.M)
					pending += accounts.Count(metric["pending"])
				}
			}
		}
	}
	return pending, nil
}

func syncTournamentParent(ctx context.Context, db *mongo.Database, owner, sub string) error {
	parent := AuthorizationEventID(owner, "")
	if parent == "" || sub == "" {
		return nil
	}
	pending, err := groupPending(ctx, db, parent, sub, false)
	if err != nil {
		return err
	}
	events := db.Collection("events")
	rows, err := store.Find[bson.M](ctx, events, bson.M{"sourceId": parent}, options.Find().SetProjection(bson.M{"subEvents.id": 1, "subEvents.groupsPending": 1, "mode": 1}))
	if err != nil {
		return err
	}
	mingle := -1
	for _, row := range rows {
		items, _ := row["subEvents"].(bson.A)
		patch, filter := bson.M{}, bson.M{"_id": row["_id"], "sourceId": parent}
		activity := 0
		for i, v := range items {
			item, _ := v.(bson.M)
			if field(item, "id") == sub {
				prefix := "subEvents." + strconv.Itoa(i) + "."
				filter[prefix+"id"] = sub
				patch[prefix+"groupsPending"] = pending
				activity += pending
			} else {
				activity += accounts.Count(item["groupsPending"])
			}
		}
		if len(patch) == 0 {
			if !strings.EqualFold(field(row, "mode"), "Mingle") || !strings.HasPrefix(sub, "mingle-round-") {
				continue
			}
			if mingle < 0 {
				mingle, err = groupPending(ctx, db, parent, sub, true)
				if err != nil {
					return err
				}
			}
			activity = mingle
		}
		patch["activity"] = activity
		if _, err := events.UpdateOne(ctx, filter, bson.M{"$set": patch}); err != nil {
			return err
		}
	}
	return nil
}
