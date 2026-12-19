package service

import (
	"cmp"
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

func mingle(event bson.M) bool { return strings.EqualFold(text(event, "mode"), "Mingle") }

// Mingle feedback is restricted to people who shared a completed table.
// Keep first encounter order across rounds, independent of the current roster.
func completedPeers(ctx context.Context, db *mongo.Database, user string, ids []string) (map[string][]string, error) {
	peers := map[string][]string{}
	if len(ids) == 0 {
		return peers, nil
	}
	rows, err := store.Find[bson.M](ctx, db.Collection("activityMingleRounds"), bson.M{"eventId": bson.M{"$in": ids}, "status": "COMPLETED"}, options.Find().SetSort(bson.D{{Key: "roundNumber", Value: 1}}).SetProjection(bson.M{"eventId": 1, "tables.memberUserIds": 1}))
	if err != nil {
		return nil, err
	}
	for _, round := range rows {
		id := text(round, "eventId")
		tables, _ := round["tables"].(bson.A)
		for _, v := range tables {
			table, _ := v.(bson.M)
			members := accounts.ProfileStrings(table["memberUserIds"])
			if slices.Contains(members, user) {
				peers[id] = append(peers[id], members...)
			}
		}
	}
	for id, ids := range peers {
		peers[id] = util.DistinctIDs(ids)
	}
	return peers, nil
}

func eventLabel(event bson.M) string {
	start := util.ParseExactInstant(text(event, "startAtIso"))
	if start == nil {
		return "Recent event"
	}
	return start.UTC().Format("Mon, Jan 2 15:04")
}

func card(event, person bson.M, host bool) bson.M {
	id, uid := text(event, "sourceId"), text(person, "userId")
	kind, role, key := "attendee", "Member", "feedback-attendee-"+id+"-"+uid
	var attendee any = uid
	if host {
		kind, role, key, attendee = "event", "Admin", "feedback-event-"+id, nil
	}
	var age any
	if n := accounts.Count(person["age"]); n > 0 {
		age = n
	}
	image := ""
	if images := accounts.ProfileStrings(person["images"]); len(images) > 0 {
		image = images[0]
	}
	return bson.M{"id": key, "eventId": id, "kind": kind, "attendeeUserId": attendee, "targetUserId": uid, "targetRole": role,
		"eventTitle": text(event, "title"), "eventSubtitle": text(event, "subtitle"), "eventImageUrl": text(event, "imageUrl"), "eventTimeframe": text(event, "timeframe"), "eventStartAtIso": text(event, "startAtIso"), "eventLabel": eventLabel(event),
		"targetName": cmp.Or(text(person, "name"), uid), "targetAge": age, "targetCity": text(person, "city"), "targetGender": gender(person), "targetTraitLabel": text(person, "traitLabel"), "targetImageUrl": image,
		"answerPrimary": "", "answerSecondary": "", "eventComment": "", "selectedTraitIds": []string{}}
}

func cardsByEvent(ctx context.Context, db *mongo.Database, profile bson.M, events []bson.M) (map[string][]bson.M, error) {
	uid := text(profile, "userId")
	ids, mingleIDs := []string{}, []string{}
	attendees := map[string][]string{}
	for _, event := range events {
		id := text(event, "sourceId")
		ids = append(ids, text(event, "creatorUserId"), text(event, "ownerUserId"))
		if mingle(event) {
			mingleIDs = append(mingleIDs, id)
			continue
		}
		attendees[id] = util.DistinctIDs(append(accounts.ProfileStrings(event["acceptedMemberUserIds"]), accounts.ProfileStrings(event["pendingMemberUserIds"])...))
		ids = append(ids, attendees[id]...)
	}
	peers, err := completedPeers(ctx, db, uid, mingleIDs)
	if err != nil {
		return nil, err
	}
	for id, list := range peers {
		attendees[id] = list
		ids = append(ids, list...)
	}
	users, err := profiles(ctx, db, util.DistinctIDs(ids))
	if err != nil {
		return nil, err
	}
	users[uid] = profile
	result := map[string][]bson.M{}
	for _, event := range events {
		id := text(event, "sourceId")
		host := users[text(event, "creatorUserId")]
		if host == nil {
			host = users[text(event, "ownerUserId")]
		}
		if host == nil {
			host = profile
		}
		hostID := text(host, "userId")
		cards := []bson.M{card(event, host, true)}
		for _, target := range attendees[id] {
			if target == uid || target == hostID || users[target] == nil {
				continue
			}
			cards = append(cards, card(event, users[target], false))
			if !mingle(event) && len(cards) == 6 {
				break
			}
		}
		result[id] = cards
	}
	return result, nil
}

func mergeAnswers(cards, answers []bson.M) {
	direct, byTarget := map[string]bson.M{}, map[string]bson.M{}
	target := func(row bson.M) string {
		if text(row, "kind") == "event" {
			return "event"
		}
		return text(row, "kind") + "-" + text(row, "targetUserId")
	}
	for _, row := range answers {
		direct[text(row, "cardId")] = row
		key := target(row)
		if byTarget[key] == nil {
			byTarget[key] = row
		}
	}
	for _, card := range cards {
		row := direct[text(card, "id")]
		if row == nil {
			row = byTarget[target(card)]
		}
		if row == nil {
			continue
		}
		card["answerPrimary"], card["answerSecondary"] = text(row, "primaryValue"), text(row, "secondaryValue")
		card["eventComment"], card["selectedTraitIds"] = text(row, "eventComment"), accounts.ProfileStrings(row["personalityTraitIds"])
	}
}

func Detail(ctx context.Context, db *mongo.Database, profile bson.M, id string) (bson.M, error) {
	out := bson.M{"eventId": id, "title": "", "submittedAtIso": "", "organizerNote": "", "cards": []bson.M{}}
	user := text(profile, "userId")
	if id == "" || user == "" {
		return out, nil
	}
	event, err := feedbackEvent(ctx, db, user, id, time.Now())
	if err != nil || event == nil {
		return out, err
	}
	cards, err := cardsByEvent(ctx, db, profile, []bson.M{event})
	if err != nil {
		return nil, err
	}
	filter := bson.M{"viewerUserId": user, "eventId": id}
	state, err := store.One[bson.M](db.Collection(states).FindOne(ctx, filter))
	if err != nil {
		return nil, err
	}
	if state != nil {
		out["submittedAtIso"], out["organizerNote"] = text(*state, "submittedAtIso"), text(*state, "organizerNote")
	}
	answers, err := store.Find[bson.M](ctx, db.Collection("feedbackAnswers"), filter)
	if err != nil {
		return nil, err
	}
	mergeAnswers(cards[id], answers)
	out["title"], out["cards"] = text(event, "title"), cards[id]
	return out, nil
}
