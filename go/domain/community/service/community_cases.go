package service

import (
	"context"
	"slices"
	"strconv"
	"strings"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	groups "github.com/fssrepository/myscoutee-server/go/domain/groups/api"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

var caseTypes = []string{"fault", "maintenance", "meter-replacement", "chimney-sweep", "renovation", "other"}

type CaseQuery struct {
	Status, CaseType, Cursor string
	PageSize                 int
	RangeStart, RangeEnd     *string
}

func casePage(cursor string, size int) (int, int, bool) {
	page := 0
	var err error
	if strings.TrimSpace(cursor) != "" {
		page, err = strconv.Atoi(cursor)
	}
	return page, min(50, max(1, size)), err == nil && page >= 0 && page <= 1000000
}

func (q CaseQuery) filter() (bson.M, []string, []string, bool) {
	statuses := []string{"open", "in-progress"}
	if strings.TrimSpace(q.Status) != "" && q.Status != "active" {
		if !slices.Contains([]string{"open", "in-progress", "completed", "cancelled", "trash"}, q.Status) {
			return nil, nil, nil, false
		}
		statuses = []string{q.Status}
	}
	types := caseTypes
	if strings.TrimSpace(q.CaseType) != "" {
		if !slices.Contains(caseTypes, q.CaseType) {
			return nil, nil, nil, false
		}
		types = []string{q.CaseType}
	}
	filter := bson.M{"baseGroupId": groups.BaseIDs[1], "status": bson.M{"$in": statuses}, "caseType": bson.M{"$in": types}}
	if q.RangeStart != nil || q.RangeEnd != nil {
		if q.RangeStart == nil || q.RangeEnd == nil {
			return nil, nil, nil, false
		}
		start, e1 := time.Parse(time.DateOnly, *q.RangeStart)
		end, e2 := time.Parse(time.DateOnly, *q.RangeEnd)
		if e1 != nil || e2 != nil || end.Before(start) || end.After(start.AddDate(0, 0, 92)) {
			return nil, nil, nil, false
		}
		from, to := start.Format(time.RFC3339), end.AddDate(0, 0, 1).Format(time.RFC3339)
		filter["boardTasks"] = bson.M{"$elemMatch": bson.M{"status": bson.M{"$ne": "deleted"}, "startAtIso": bson.M{"$ne": nil, "$lt": to}, "$or": bson.A{bson.M{"endAtIso": bson.M{"$gt": from}}, bson.M{"endAtIso": nil, "startAtIso": bson.M{"$gte": from}}}}}
	}
	return filter, statuses, types, true
}
func CasesPage(ctx context.Context, db *mongo.Database, actor string, q CaseQuery) (bson.M, int) {
	filter, statuses, types, ok := q.filter()
	page, size, valid := casePage(q.Cursor, q.PageSize)
	if !ok || !valid {
		return nil, 400
	}
	managed, err := memberGroups(ctx, db, actor, true)
	if err != nil {
		return nil, 503
	}
	filter["$or"] = bson.A{bson.M{"participantAccountIds": actor}, bson.M{"communityId": bson.M{"$in": managed}}}
	opts := options.Find()
	if q.RangeStart == nil {
		opts.SetSort(bson.D{{Key: "updatedAtIso", Value: -1}, {Key: "_id", Value: 1}}).SetLimit(int64(size))
		if page > 0 {
			opts.SetSkip(int64(page * size))
		}
	}
	rows, err := store.Find[bson.M](ctx, db.Collection(cases), filter, opts)
	if err != nil {
		return nil, 503
	}
	items, menu, err := caseItems(ctx, db, actor, rows, true)
	if err != nil {
		return nil, 503
	}
	counters := map[string]int{"total": accounts.Count(menu["communityCases"])}
	for k, v := range menu {
		if suffix, ok := strings.CutPrefix(k, "communityCase_"); ok {
			if s, t, ok := strings.Cut(suffix, "__"); ok {
				counters[strings.ReplaceAll(s+":"+t, "_", "-")] = accounts.Count(v)
			}
		}
	}
	total := 0
	var next any
	if q.RangeStart != nil {
		total = len(rows)
	} else {
		for _, s := range statuses {
			for _, t := range types {
				total += counters[s+":"+t]
			}
		}
		if (page+1)*size < total {
			next = strconv.Itoa(page + 1)
		}
	}
	return bson.M{"items": items, "total": total, "nextCursor": next, "context": counters}, 200
}
func caseConversation(row bson.M) CaseConversation {
	c := CaseConversation{ID: documentID(row), Base: text(row, "baseGroupId"), Owner: text(row, "ownerAccountId"), Participants: accounts.ProfileStrings(row["participantAccountIds"]), Audience: accounts.ProfileStrings(row["audienceAccountIds"]), Chat: accounts.ProfileStrings(row["chatAccountIds"]), States: map[string]string{}}
	states, _ := row["memberStates"].(bson.M)
	for k, v := range states {
		if s, ok := v.(string); ok {
			c.States[k] = s
		}
	}
	for _, s := range caseDocuments(row, "support") {
		c.Support = append(c.Support, CaseSupport{Account: text(s, "accountId"), Status: text(s, "status")})
	}
	return c
}

func visibleCase(ctx context.Context, db *mongo.Database, actor, id string) (bson.M, int) {
	found, err := store.One[bson.M](db.Collection(cases).FindOne(ctx, bson.M{"_id": store.MongoID(id), "baseGroupId": groups.BaseIDs[1]}))
	if err != nil {
		return nil, 503
	}
	if found == nil {
		return nil, 404
	}
	row := *found
	c := caseConversation(row)
	status, _ := c.membership(actor)
	if c.Owner == actor || status != "" && status != "removed" {
		return row, 200
	}
	admin, err := isAdmin(ctx, db, text(row, "communityId"), actor)
	if err != nil {
		return nil, 503
	}
	if !admin {
		return nil, 404
	}
	return row, 200
}
func CaseDetail(ctx context.Context, db *mongo.Database, actor, id string, read bool) (bson.M, int) {
	row, status := visibleCase(ctx, db, actor, id)
	if status != 200 {
		return nil, status
	}
	if read {
		_, err := db.Collection(cases).UpdateOne(ctx, bson.M{"_id": store.MongoID(id), "attentionAccountIds": actor}, bson.M{"$pull": bson.M{"attentionAccountIds": actor}, "$inc": bson.M{"version": 0}})
		if err != nil {
			return nil, 503
		}
		return CaseDetail(ctx, db, actor, id, false)
	}
	return caseDetailItem(ctx, db, actor, row)
}
func caseDetailItem(ctx context.Context, db *mongo.Database, actor string, row bson.M) (bson.M, int) {
	items, _, err := caseItems(ctx, db, actor, []bson.M{row}, false)
	if err != nil {
		return nil, 503
	}
	return items[0], 200
}
