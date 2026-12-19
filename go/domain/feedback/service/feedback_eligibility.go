package service

import (
	"context"
	"errors"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	events "github.com/fssrepository/myscoutee-server/go/domain/events/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

type eligibilityKey struct{ viewer, event string }

func preference(event bson.M) int {
	score := len(util.DistinctIDs(accounts.ProfileStrings(event["acceptedMemberUserIds"])))
	if text(event, "ownerUserId") == text(event, "creatorUserId") {
		score += 1_000_000
	}
	return score
}

func feedbackBucket(row bson.M) string {
	if row["removed"] == true {
		return "removed"
	}
	if text(row, "submittedAtIso") != "" {
		return "feedbacked"
	}
	return "pending"
}

func eligibilityChange(key eligibilityKey, state bson.M, desired bool, now string) bson.M {
	bucket := feedbackBucket(state)
	legacy := bucket != "pending"
	current := state["eligible"] == true || state["eligible"] == nil && legacy
	if current == desired && (!desired || state["eligible"] != nil && state["counterTracked"] != nil) {
		return nil
	}
	fields := bson.M{"eligible": desired, "counterTracked": desired, "updatedDate": now, "updatedUser": "feedback-counter"}
	if state == nil {
		fields["viewerUserId"], fields["eventId"] = key.viewer, key.event
		fields["syncKey"], fields["version"], fields["removed"] = util.UUID(), int64(0), false
		fields["createdDate"], fields["createdUser"] = now, "feedback-counter"
	}
	if desired != current && (desired || state["counterTracked"] == true || legacy) {
		amount := int32(1)
		if !desired {
			amount = -1
		}
		delta := bson.M{"ownEvents": 0, "pending": 0, "feedbacked": 0, "removed": 0}
		delta[bucket] = amount
		prepareChange(fields, bson.M{key.viewer: delta})
	}
	return fields
}

// The state and outstanding change share a version. Never overwrite another
// change before its account receipt has been acknowledged.
func saveState(ctx context.Context, db *mongo.Database, state, fields bson.M) error {
	c := db.Collection(states)
	if state == nil {
		if _, err := c.InsertOne(ctx, fields); err != nil {
			return err
		}
	} else {
		id := state["_id"]
		if s, ok := id.(string); ok {
			id = store.MongoID(s)
		}
		result, err := c.UpdateOne(ctx, bson.M{"_id": id, "version": state["version"], "counterChangeId": nil}, bson.M{"$set": fields, "$inc": bson.M{"version": int64(1)}})
		if err != nil {
			return err
		}
		if result.MatchedCount != 1 {
			return errors.New("concurrent feedback change")
		}
	}
	return finishChange(ctx, db, fields)
}

func SyncFeedbackEligibility(ctx context.Context, db *mongo.Database, ids []string, now time.Time) error {
	_, err := ProjectFeedbackEligibility(ctx, db, ids, now)
	return err
}
func ProjectFeedbackEligibility(ctx context.Context, db *mongo.Database, ids []string, now time.Time) (int, error) {
	updated := 0
	ids = util.DistinctIDs(ids)
	if len(ids) == 0 {
		return updated, nil
	}
	collection := db.Collection("events")
	rows, err := store.Find[bson.M](ctx, collection, bson.M{"sourceId": bson.M{"$in": ids}, "generated": bson.M{"$ne": true}}, options.Find().SetProjection(bson.M{"sourceId": 1, "creatorUserId": 1, "ownerUserId": 1, "admins": 1, "acceptedMemberUserIds": 1, "status": 1, "endAtIso": 1}))
	if err != nil {
		return updated, err
	}
	preferred := map[string]bson.M{}
	for _, event := range rows {
		id := text(event, "sourceId")
		if old := preferred[id]; old == nil || preference(event) > preference(old) {
			preferred[id] = event
		}
	}
	desired := map[eligibilityKey]bool{}
	markers := map[bool][]string{}
	for _, id := range ids {
		event := preferred[id]
		end := util.ParseExactInstant(text(event, "endAtIso"))
		valid := end != nil && events.StoredStatus(event) != "T"
		waiting := valid && end.Add(2*time.Hour).After(now)
		markers[!waiting] = append(markers[!waiting], id)
		if !valid || waiting {
			continue
		}
		excluded := map[string]bool{text(event, "ownerUserId"): true, text(event, "creatorUserId"): true}
		for _, uid := range accounts.ProfileStrings(event["admins"]) {
			excluded[uid] = true
		}
		for _, uid := range accounts.ProfileStrings(event["acceptedMemberUserIds"]) {
			if !excluded[uid] {
				desired[eligibilityKey{uid, id}] = true
			}
		}
	}
	existing, err := store.Find[bson.M](ctx, db.Collection(states), bson.M{"eventId": bson.M{"$in": ids}}, options.Find().SetSort(bson.D{{Key: "eventId", Value: 1}, {Key: "updatedDate", Value: -1}}))
	if err != nil {
		return updated, err
	}
	stamp := util.ISO(now)
	seen := map[eligibilityKey]bool{}
	for _, state := range existing {
		if err := finishPrevious(ctx, db, state); err != nil {
			return updated, err
		}
		key := eligibilityKey{text(state, "viewerUserId"), text(state, "eventId")}
		if key.viewer == "" || key.event == "" || seen[key] {
			continue
		}
		seen[key] = true
		if fields := eligibilityChange(key, state, desired[key], stamp); fields != nil {
			if fields["counterChangeId"] != nil {
				updated++
			}
			if err := saveState(ctx, db, state, fields); err != nil {
				return updated, err
			}
		}
		delete(desired, key)
	}
	for key := range desired {
		updated++
		if err := saveState(ctx, db, nil, eligibilityChange(key, nil, true, stamp)); err != nil {
			return updated, err
		}
	}
	for _, projected := range []bool{true, false} {
		if sources := markers[projected]; len(sources) > 0 {
			if _, err := collection.UpdateMany(ctx, bson.M{"sourceId": bson.M{"$in": sources}}, bson.M{"$set": bson.M{"feedbackCountersProjected": projected}}); err != nil {
				return updated, err
			}
		}
	}
	return updated, nil
}
