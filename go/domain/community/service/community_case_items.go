package service

import (
	"context"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"slices"
	"strings"
)

func caseDocuments(row bson.M, key string) []bson.M {
	values, _ := row[key].(bson.A)
	docs := make([]bson.M, 0, len(values))
	for _, v := range values {
		if d, ok := v.(bson.M); ok {
			docs = append(docs, d)
		}
	}
	return docs
}
func caseItems(ctx context.Context, db *mongo.Database, actor string, rows []bson.M, page bool) ([]bson.M, bson.M, error) {
	groupIDs := map[string]bool{}
	accountsByID := map[string]bool{}
	if page {
		accountsByID[actor] = true
	}
	for _, row := range rows {
		if id := text(row, "communityId"); id != "" {
			groupIDs[id] = true
		}
		for _, id := range accounts.ProfileStrings(row["participantAccountIds"]) {
			accountsByID[id] = true
		}
		for _, rec := range caseDocuments(row, "recommendations") {
			accountsByID[text(rec, "accountId")] = true
			accountsByID[text(rec, "providerAccountId")] = true
		}
	}
	names, err := communityNames(ctx, db, groupIDs)
	if err != nil {
		return nil, nil, err
	}
	people := map[string]bson.M{}
	if len(accountsByID) > 0 {
		ids := []string{}
		for id := range accountsByID {
			ids = append(ids, id)
		}
		projection := bson.M{"userId": 1, "name": 1, "gender": 1, "images": bson.M{"$slice": 1}}
		if page {
			projection["menuCounters"] = 1
		}
		users, err := store.Find[bson.M](ctx, db.Collection("users"), bson.M{"userId": bson.M{"$in": ids}}, options.Find().SetProjection(projection))
		if err != nil {
			return nil, nil, err
		}
		for _, user := range users {
			people[text(user, "userId")] = user
		}
	}
	items := make([]bson.M, 0, len(rows))
	for _, row := range rows {
		items = append(items, caseItem(row, actor, names[text(row, "communityId")], people))
	}
	menu, _ := people[actor]["menuCounters"].(bson.M)
	return items, menu, nil
}
func communityNames(ctx context.Context, db *mongo.Database, ids map[string]bool) (map[string]string, error) {
	names := map[string]string{}
	if len(ids) == 0 {
		return names, nil
	}
	keys := []store.MongoID{}
	for id := range ids {
		keys = append(keys, store.MongoID(id))
	}
	rows, err := store.Find[bson.M](ctx, db.Collection("communityGroups"), bson.M{"_id": bson.M{"$in": keys}}, options.Find().SetProjection(bson.M{"name": 1}))
	for _, row := range rows {
		names[documentID(row)] = text(row, "name")
	}
	return names, err
}

// Expose only the fields of the corresponding Java record, including for embedded values.
func caseFields(row bson.M, fields string) bson.M {
	out := bson.M{}
	for _, key := range strings.Fields(fields) {
		if key == "id" {
			out[key] = documentID(row)
		} else {
			out[key] = row[key]
		}
	}
	return out
}
func caseValues(row bson.M, key, fields string) []bson.M {
	values := caseDocuments(row, key)
	for i, v := range values {
		values[i] = caseFields(v, fields)
	}
	return values
}
func caseItem(row bson.M, actor, name string, people map[string]bson.M) bson.M {
	c := caseConversation(row)
	status, _ := c.membership(actor)
	owner := actor == c.Owner
	review := owner || status == "accepted"
	item := caseFields(row, "id communityId ownerAccountId title description caseType status scheduledTaskId dueAtIso createdAtIso updatedAtIso version")
	item["communityName"] = name
	item["audienceAll"] = row["audienceAll"] == true
	item["audienceAccountIds"] = c.Audience
	item["affectedCount"] = len(c.Audience)
	members := []bson.M{}
	for _, id := range c.Participants {
		user := people[id]
		if user == nil {
			continue
		}
		gender := "man"
		if strings.EqualFold(text(user, "gender"), "woman") {
			gender = "woman"
		}
		var avatar any
		if imgs, ok := user["images"].(bson.A); ok && len(imgs) > 0 {
			avatar = imgs[0]
		}
		membership, _ := c.membership(id)
		members = append(members, bson.M{"accountId": id, "name": user["name"], "avatarUrl": avatar, "gender": gender, "status": membership})
	}
	item["members"] = members
	item["support"] = caseValues(row, "support", "accountId serviceId status")
	recs := caseValues(row, "recommendations", "accountId providerAccountId serviceId")
	for _, rec := range recs {
		rec["providerName"] = text(people[text(rec, "providerAccountId")], "name")
		rec["recommenderName"] = text(people[text(rec, "accountId")], "name")
	}
	item["recommendations"] = recs
	item["offers"] = []bson.M{}
	if review {
		item["offers"] = caseOffers(row)
	}
	item["boardTasks"] = caseTasks(row)
	item["membershipStatus"] = nil
	if status != "" {
		item["membershipStatus"] = status
	}
	item["canReviewOffers"] = review
	item["canChat"] = c.Includes(actor, "")
	item["chatAccountIds"] = c.Chat
	item["canManage"] = owner
	item["canTakeOver"] = row["ownerAccountId"] == nil && row["status"] != "trash" && (status == "invited" || status == "accepted")
	item["unread"] = slices.Contains(accounts.ProfileStrings(row["attentionAccountIds"]), actor)
	return item
}

func caseOffers(row bson.M) []bson.M {
	offers := []bson.M{}

	for _, o := range caseDocuments(row, "offers") {
		offer := caseFields(o, "id providerAccountId serviceId amount currency note status createdAtIso workPolicy refundPolicy")
		for _, key := range []string{"workPolicies", "refundPolicies"} {
			offer[key] = caseValues(o, key, "id title description required")
		}
		offers = append(offers, offer)
	}

	return offers
}
func caseTasks(row bson.M) []bson.M {
	tasks := caseValues(row, "boardTasks", "id title description status assigneeAccountIds dependsOnIds startAtIso endAtIso offerIds")
	for _, t := range tasks {
		if t["offerIds"] == nil {
			t["offerIds"] = bson.A{}
		}
	}
	return tasks
}
