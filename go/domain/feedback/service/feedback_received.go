package service

import (
	"cmp"
	"context"
	"maps"
	"slices"
	"strings"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	events "github.com/fssrepository/myscoutee-server/go/domain/events/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

func feedbackEvents(ctx context.Context, db *mongo.Database, user string, organizer bool, campaign, eventID string) ([]bson.M, error) {
	membership := "acceptedMemberUserIds"
	if organizer {
		membership = "admins"
	}
	filter := bson.M{membership: user, "generated": bson.M{"$ne": true}, "sourceId": bson.M{"$exists": true, "$ne": ""}}
	if eventID != "" {
		filter["sourceId"] = eventID
	}
	projection := bson.M{"sourceId": 1, "creatorUserId": 1, "ownerUserId": 1, "admins": 1, "acceptedMemberUserIds": 1, "pendingMemberUserIds": 1, "status": 1, "endAtIso": 1, "startAtIso": 1, "title": 1, "subtitle": 1, "imageUrl": 1, "timeframe": 1, "mode": 1, "campaignId": 1}
	rows, err := store.Find[bson.M](ctx, db.Collection("events"), filter, options.Find().SetProjection(projection))
	if err != nil {
		return nil, err
	}
	preferred := map[string]bson.M{}
	for _, event := range rows {
		id := text(event, "sourceId")
		if id != "" && (preferred[id] == nil || preferEvent(event, preferred[id])) {
			preferred[id] = event
		}
	}
	now := time.Now()
	out := []bson.M{}
	for _, event := range preferred {
		if events.StoredStatus(event) == "T" || !unlocked(event, now) || organizer != slices.Contains(owners(event), user) {
			continue
		}
		if strings.TrimSpace(campaign) != "" && event["campaignId"] != campaign {
			continue
		}
		out = append(out, event)
	}
	start := func(event bson.M) int64 {
		if t := util.ParseExactInstant(text(event, "startAtIso")); t != nil {
			return t.UnixMilli()
		}
		return 1<<63 - 1
	}
	slices.SortFunc(out, func(a, b bson.M) int {
		return cmp.Or(cmp.Compare(start(a), start(b)), cmp.Compare(text(a, "title"), text(b, "title")), cmp.Compare(text(a, "sourceId"), text(b, "sourceId")))
	})
	return out, nil
}

func profiles(ctx context.Context, db *mongo.Database, ids []string) (map[string]bson.M, error) {
	byID := map[string]bson.M{}
	if len(ids) == 0 {
		return byID, nil
	}
	rows, err := store.Find[bson.M](ctx, db.Collection("users"), bson.M{"userId": bson.M{"$in": ids}}, options.Find().SetProjection(bson.M{"userId": 1, "name": 1, "initials": 1, "gender": 1, "images": 1, "age": 1, "city": 1, "traitLabel": 1}))
	if err != nil {
		return nil, err
	}
	for _, u := range rows {
		byID[text(u, "userId")] = u
	}
	return byID, nil
}
func gender(u bson.M) string {
	if text(u, "gender") == "woman" {
		return "woman"
	}
	return "man"
}
func receivedStamp(entry bson.M) string {
	return cmp.Or(text(entry, "updatedAtIso"), text(entry, "submittedAtIso"))
}

func receivedEntries(ctx context.Context, db *mongo.Database, user string, ids []string) (map[string][]bson.M, error) {

	entries := map[string][]bson.M{}
	byKey := map[eligibilityKey]bson.M{}
	filter := bson.M{"eventId": bson.M{"$in": ids}, "viewerUserId": bson.M{"$ne": user}}
	for _, source := range []struct{ name, order string }{{states, "updatedDate"}, {"feedbackAnswers", "submittedAtIso"}} {
		rows, err := store.Find[bson.M](ctx, db.Collection(source.name), filter, options.Find().SetSort(bson.D{{Key: "eventId", Value: 1}, {Key: source.order, Value: -1}}))
		if err != nil {
			return nil, err
		}
		for _, row := range rows {
			id, uid := text(row, "eventId"), text(row, "viewerUserId")
			if uid == "" || uid == user || id == "" {
				continue
			}
			key := eligibilityKey{uid, id}
			entry := byKey[key]
			if entry == nil {
				entry = bson.M{"viewerUserId": uid, "eventId": id, "organizerNote": "", "answers": []bson.M{}}
				byKey[key] = entry
				entries[id] = append(entries[id], entry)

			}
			entry["submittedAtIso"] = cmp.Or(text(entry, "submittedAtIso"), text(row, "submittedAtIso"))
			entry["updatedAtIso"] = cmp.Or(text(entry, "updatedAtIso"), text(row, source.order))
			if source.name == states {
				entry["organizerNote"] = text(row, "organizerNote")
			} else {
				entry["answers"] = append(entry["answers"].([]bson.M), answerDTO(row))
			}
		}
	}
	return entries, nil
}

func receivedByEvent(ctx context.Context, db *mongo.Database, user string, owned []bson.M) ([]bson.M, error) {
	out := []bson.M{}
	if len(owned) == 0 {
		return out, nil
	}
	ids := []string{}
	for _, event := range owned {
		ids = append(ids, text(event, "sourceId"))
	}
	entries, err := receivedEntries(ctx, db, user, ids)
	if err != nil {
		return nil, err
	}
	viewers := map[string]bool{}
	for _, rows := range entries {
		for _, entry := range rows {
			viewers[text(entry, "viewerUserId")] = true
		}
	}
	users, err := profiles(ctx, db, slices.Collect(maps.Keys(viewers)))
	if err != nil {
		return nil, err
	}
	for _, id := range ids {
		list := []bson.M{}
		for _, entry := range entries[id] {
			if entry["organizerNote"] == "" && len(entry["answers"].([]bson.M)) == 0 {
				continue
			}
			uid := text(entry, "viewerUserId")
			u := users[uid]
			name := cmp.Or(text(u, "name"), uid)
			entry["viewerName"], entry["viewerInitials"], entry["viewerGender"] = name, cmp.Or(text(u, "initials"), util.Initials(name)), gender(u)
			image := ""
			if images, _ := u["images"].(bson.A); len(images) > 0 {
				image, _ = images[0].(string)
			}
			entry["viewerImageUrl"] = strings.TrimSpace(image)
			list = append(list, entry)
		}
		if len(list) > 0 {
			slices.SortStableFunc(list, func(a, b bson.M) int { return cmp.Compare(receivedStamp(b), receivedStamp(a)) })
			out = append(out, bson.M{"eventId": id, "entries": list})
		}
	}
	return out, nil
}

func Received(ctx context.Context, db *mongo.Database, user string) ([]bson.M, error) {
	owned, err := feedbackEvents(ctx, db, user, true, "", "")
	if err != nil {
		return nil, err
	}
	return receivedByEvent(ctx, db, user, owned)
}

func Stat(ctx context.Context, db *mongo.Database, profile bson.M, id string) (bson.M, error) {
	result := bson.M{"eventId": id, "totalResponses": 0, "sections": []bson.M{}}
	user := text(profile, "userId")
	if id == "" || user == "" {
		return result, nil
	}
	owned, err := feedbackEvents(ctx, db, user, true, "", id)
	if err != nil || len(owned) == 0 {
		return result, err
	}
	entries, err := receivedEntries(ctx, db, user, []string{id})
	if err != nil {
		return nil, err
	}
	total := 0
	counts := map[string]map[string]int{"overall": {}, "improve": {}, "traits": {}}
	for _, entry := range entries[id] {
		answers := entry["answers"].([]bson.M)
		if text(entry, "organizerNote") == "" && len(answers) == 0 {
			continue
		}
		total++
		var primary, secondary string
		var traits []string
		for _, answer := range answers {
			if !strings.EqualFold(text(answer, "kind"), "event") {
				continue
			}
			primary = cmp.Or(primary, text(answer, "primaryValue"))
			secondary = cmp.Or(secondary, text(answer, "secondaryValue"))
			if len(traits) == 0 {
				traits = util.DistinctIDs(answer["personalityTraitIds"].([]string))
			}
		}
		if primary != "" {
			counts["overall"][primary]++
		}
		if secondary != "" {
			counts["improve"][secondary]++
		}
		for _, key := range traits {
			counts["traits"][key]++
		}
	}
	sections := []bson.M{}
	for _, name := range []string{"overall", "improve", "traits"} {
		values := counts[name]
		keys := slices.SortedFunc(maps.Keys(values), func(a, b string) int { return cmp.Or(cmp.Compare(values[b], values[a]), cmp.Compare(a, b)) })
		choices := []bson.M{}
		for _, key := range keys {
			choices = append(choices, bson.M{"key": key, "count": values[key]})
		}
		sections = append(sections, bson.M{"key": name, "responseCount": total, "options": choices})
	}
	result["totalResponses"], result["sections"] = total, sections
	return result, nil
}
