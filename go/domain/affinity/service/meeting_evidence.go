package service

import (
	"context"
	"fmt"
	"slices"
	"unicode/utf16"

	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

func meetingWrite(event, title, at, left, right string) mongo.WriteModel {
	const system = "event-friendship-projection"
	key := fmt.Sprintf("event-met:%d:%s:%d:%s:%s", util.Length(event), event, util.Length(left), left, right)
	identity := bson.M{"_id": key, "syncKey": key, "mode": "single", "createdDate": at, "createdUser": system, "ownerUserId": left, "relatedUserId": right, "scoreGiven": 0, "scoreReceived": 0, "mutuallyRated": false}
	update := bson.M{"updatedDate": at, "updatedUser": system, "met": true, "metEventId": event, "eventName": title}
	filter := bson.M{"mode": "single", "campaignId": nil, "$or": bson.A{bson.M{"ownerUserId": left, "relatedUserId": right}, bson.M{"ownerUserId": right, "relatedUserId": left}, bson.M{"syncKey": key}}}
	return mongo.NewUpdateOneModel().SetFilter(filter).SetUpdate(bson.M{"$set": update, "$setOnInsert": identity}).SetUpsert(true)
}

// Each table is a separate meeting. Regular events pass all participants as one table.
func RecordMeetings(ctx context.Context, db *mongo.Database, event, title, stamp string, tables [][]string, refresh RefreshViewers) error {
	at := util.ParseExactInstant(stamp)
	if at == nil {
		return fmt.Errorf("invalid meeting time for %s", event)
	}
	stamp = util.ISO(*at)
	ratingWrite.Lock()
	defer ratingWrite.Unlock()
	writes := make([]mongo.WriteModel, 0, 500)
	flush := func() error {
		if len(writes) == 0 {
			return nil
		}
		_, err := db.Collection("userRates").BulkWrite(ctx, writes, options.BulkWrite().SetOrdered(false))
		writes = writes[:0]
		return err
	}
	seen := map[pairKey]bool{}
	participants := []string{}
	for _, table := range tables {
		ids := util.DistinctIDs(table)
		if len(ids) < 2 {
			continue
		}
		slices.SortFunc(ids, func(a, b string) int { return slices.Compare(utf16.Encode([]rune(a)), utf16.Encode([]rune(b))) })
		participants = append(participants, ids...)
		for i, left := range ids {
			for _, right := range ids[i+1:] {
				if len(tables) > 1 {
					key := pairKey{left, right}
					if seen[key] {
						continue
					}
					seen[key] = true
				}
				writes = append(writes, meetingWrite(event, title, stamp, left, right))
				if len(writes) == 500 {
					if err := flush(); err != nil {
						return err
					}
				}
			}
		}
	}
	if err := flush(); err != nil {
		return err
	}
	return projectRecordedMeetings(ctx, db, util.DistinctIDs(participants), refresh)
}
func projectRecordedMeetings(ctx context.Context, db *mongo.Database, ids []string, refresh RefreshViewers) error {
	if len(ids) == 0 {
		return nil
	}
	all, err := rawRates(ctx, db, ids, nil)
	if err != nil {
		return err
	}
	participants := map[string]bool{}
	for _, id := range ids {
		participants[id] = true
	}
	meetings := []bson.M{}
	var profiles map[string]bson.M
	for _, r := range all {
		if r["met"] == true && participants[field(r, "ownerUserId")] && participants[field(r, "relatedUserId")] {
			meetings = append(meetings, r)
		}
	}
	if len(meetings) > 0 {
		if profiles, err = persistRatings(ctx, db, meetings, all); err != nil {
			return err
		}
		if err := projectMutualMeetings(ctx, db, meetings, refresh); err != nil {
			return err
		}
	}
	if err := refreshHomeRatings(ctx, db, ids, meetings); err != nil {
		return err
	}
	for _, u := range profiles {
		if err := UserChanged(ctx, db, u); err != nil {
			return err
		}
	}
	return nil
}
