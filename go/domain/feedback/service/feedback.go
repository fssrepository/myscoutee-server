package service

import (
	"cmp"
	"context"
	"slices"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-server/go/domain/access/security"
	events "github.com/fssrepository/myscoutee-server/go/domain/events/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

func nullableID(value string) any {
	if value == "" {
		return nil
	}
	return value
}

func answerDTO(answer bson.M) bson.M {
	out := bson.M{}
	for _, key := range []string{"eventId", "cardId", "targetUserId"} {
		out[key] = nullableID(text(answer, key))
	}
	for _, key := range []string{"kind", "targetRole", "primaryValue", "secondaryValue", "eventComment", "submittedAtIso"} {
		out[key] = text(answer, key)
	}
	for _, key := range []string{"personalityTraitIds", "tags"} {
		out[key] = accounts.ProfileStrings(answer[key])
	}
	return out
}

func stateStamp(row bson.M) string {
	if row["removed"] == true {
		return cmp.Or(text(row, "removedAtIso"), text(row, "updatedDate"), text(row, "submittedAtIso"), text(row, "createdDate"))
	}
	return cmp.Or(text(row, "submittedAtIso"), text(row, "updatedDate"), text(row, "createdDate"))
}

func QueryStates(ctx context.Context, db *mongo.Database, user string) ([]bson.M, error) {
	answers, err := store.Find[bson.M](ctx, db.Collection("feedbackAnswers"), bson.M{"viewerUserId": user}, options.Find().SetSort(bson.D{{Key: "eventId", Value: 1}, {Key: "submittedAtIso", Value: -1}}))
	if err != nil {
		return nil, err
	}
	byEvent := map[string]bson.M{}
	for _, answer := range answers {
		id, card := text(answer, "eventId"), text(answer, "cardId")
		if id == "" || card == "" {
			continue
		}
		if byEvent[id] == nil {
			byEvent[id] = bson.M{}
		}
		byEvent[id][card] = answerDTO(answer)
	}
	rows, err := store.Find[bson.M](ctx, db.Collection(states), bson.M{"viewerUserId": user}, options.Find().SetSort(bson.D{{Key: "updatedDate", Value: -1}}))
	if err != nil {
		return nil, err
	}
	slices.SortStableFunc(rows, func(a, b bson.M) int { return cmp.Compare(stateStamp(b), stateStamp(a)) })
	out := make([]bson.M, 0, len(rows))
	for _, row := range rows {
		id := text(row, "eventId")
		cards := byEvent[id]
		if cards == nil {
			cards = bson.M{}
		}
		out = append(out, bson.M{"eventId": nullableID(id), "removed": row["removed"] == true, "submittedAtIso": text(row, "submittedAtIso"), "removedAtIso": text(row, "removedAtIso"), "organizerNote": text(row, "organizerNote"), "answersByCardId": cards})
	}
	return out, nil
}

func owners(event bson.M) []string {
	return util.DistinctIDs(append(accounts.ProfileStrings(event["admins"]), text(event, "ownerUserId"), text(event, "creatorUserId")))
}

func preferEvent(next, current bson.M) bool {
	canonical := func(e bson.M) bool {
		return text(e, "creatorUserId") != "" && text(e, "creatorUserId") == text(e, "ownerUserId")
	}
	if canonical(next) != canonical(current) {
		return canonical(next)
	}
	count := func(e bson.M) int { return len(util.DistinctIDs(accounts.ProfileStrings(e["acceptedMemberUserIds"]))) }
	return count(next) >= count(current)
}
func unlocked(event bson.M, now time.Time) bool {
	end := util.ParseExactInstant(text(event, "endAtIso"))
	return end != nil && now.UnixMilli() >= end.Add(2*time.Hour).UnixMilli()
}

func feedbackEvent(ctx context.Context, db *mongo.Database, user, id string, now time.Time) (bson.M, error) {
	rows, err := store.Find[bson.M](ctx, db.Collection("events"), bson.M{"sourceId": id})
	if err != nil {
		return nil, err
	}
	var event bson.M
	for _, row := range rows {
		if event == nil || preferEvent(row, event) {
			event = row
		}
	}
	if !unlocked(event, now) || events.StoredStatus(event) == "T" || slices.Contains(owners(event), user) || !slices.Contains(accounts.ProfileStrings(event["acceptedMemberUserIds"]), user) {
		return nil, nil
	}
	return event, nil
}

func stateForWrite(ctx context.Context, db *mongo.Database, user, id, now string) (bson.M, bson.M, error) {
	row, err := store.One[bson.M](db.Collection(states).FindOne(ctx, bson.M{"viewerUserId": user, "eventId": id}))
	if err != nil {
		return nil, nil, err
	}
	fields := bson.M{"updatedUser": user, "updatedDate": now}
	if row == nil {
		fields["viewerUserId"], fields["eventId"], fields["syncKey"] = user, id, util.UUID()
		fields["removed"], fields["organizerNote"], fields["version"] = false, "", int64(0)
		fields["createdUser"], fields["createdDate"] = user, now
		return nil, fields, nil
	}
	if err := finishPrevious(ctx, db, *row); err != nil {
		return nil, nil, err
	}
	return *row, fields, nil
}

func prepareTransition(fields, state, event bson.M, user string, submitted, removed bool) {
	before := feedbackBucket(state)
	after := "pending"
	if removed {
		after = "removed"
	} else if submitted {
		after = "feedbacked"
	}
	if before == after {
		return
	}
	delta := bson.M{"ownEvents": 0, "pending": 0, "feedbacked": 0, "removed": 0}
	delta[before], delta[after] = -1, 1
	deltas := bson.M{user: delta}
	if (before == "feedbacked") != (after == "feedbacked") {
		amount := -1
		if after == "feedbacked" {
			amount = 1
		}
		for _, uid := range owners(event) {
			entry, ok := deltas[uid].(bson.M)
			if !ok {
				entry = bson.M{"pending": 0, "feedbacked": 0, "removed": 0}
				deltas[uid] = entry
			}
			entry["ownEvents"] = amount
		}
	}
	prepareChange(fields, deltas)
}

func ChangeState(ctx context.Context, db *mongo.Database, profile bson.M, action, id, note string) int {
	user := text(profile, "userId")
	allowed, err := security.EventMemberAllowed(ctx, db, "feedback."+action, id, profile)
	if err != nil {
		return 503
	}
	if !allowed {
		return 403
	}
	now := time.Now()
	var event bson.M
	if action != "note" {
		event, err = feedbackEvent(ctx, db, user, id, now)
		if err != nil {
			return 503
		}
		if event == nil {
			return 404
		}
	}
	stamp := util.ISO(now)
	state, fields, err := stateForWrite(ctx, db, user, id, stamp)
	if err != nil {
		return 503
	}
	if action == "note" {
		fields["organizerNote"] = note
	} else {
		removed := action == "remove"
		fields["removed"] = removed
		if removed {
			fields["removedAtIso"] = stamp
		} else {
			fields["removedAtIso"] = nil
		}
		prepareTransition(fields, state, event, user, text(state, "submittedAtIso") != "", removed)
	}
	if err := saveState(ctx, db, state, fields); err != nil {
		return 503
	}
	return 200
}
