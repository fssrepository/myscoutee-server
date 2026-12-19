package service

import (
	"context"
	"maps"
	"slices"
	"strconv"
	"strings"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	groups "github.com/fssrepository/myscoutee-server/go/domain/groups/api"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

const taskDate = "2006-01-02T15:04:05.000Z"

type SaveTaskRequest struct {
	SaveCaseRequest
	StartAtIso, Frequency string
}

func TasksPage(ctx context.Context, db *mongo.Database, actor, status, cursor string, size int) (bson.M, int) {
	page, limit, ok := casePage(cursor, size)
	if !ok || !slices.Contains([]string{"active", "paused", "trash"}, status) {
		return nil, 400
	}
	managed, err := memberGroups(ctx, db, actor, true)
	if err != nil {
		return nil, 503
	}
	joined, err := memberGroups(ctx, db, actor, false)
	if err != nil {
		return nil, 503
	}
	filter := bson.M{"baseGroupId": groups.BaseIDs[1], "$or": bson.A{
		bson.M{"communityId": nil, "ownerAccountId": actor},
		bson.M{"communityId": bson.M{"$in": managed}},
		bson.M{"communityId": bson.M{"$in": joined}, "$or": bson.A{bson.M{"audienceAll": true}, bson.M{"audienceAccountIds": actor}}},
	}}
	if status == "trash" {
		filter["deleted"] = true
	} else {
		filter["deleted"] = bson.M{"$ne": true}
		filter["enabled"] = status == "active"
	}
	opts := options.Find().SetSort(taskOrder()).SetLimit(int64(limit))
	if page > 0 {
		opts.SetSkip(int64(page * limit))
	}
	rows, err := store.Find[bson.M](ctx, db.Collection(scheduled), filter, opts)
	if err != nil {
		return nil, 503
	}
	items, err := taskItems(ctx, db, actor, rows, managed)
	if err != nil {
		return nil, 503
	}
	user, err := store.One[bson.M](db.Collection("users").FindOne(ctx, bson.M{"userId": actor}, options.FindOne().SetProjection(bson.M{"menuCounters": 1})))
	if err != nil {
		return nil, 503
	}
	var menu bson.M
	if user != nil {
		menu, _ = (*user)["menuCounters"].(bson.M)
	}
	counters := map[string]int{}
	for _, key := range []string{"active", "paused", "trash"} {
		counters[key] = accounts.Count(menu["communityTask_"+key])
	}
	counters["total"] = counters["active"] + counters["paused"]
	total := counters[status]
	var next any
	if (page+1)*limit < total {
		next = strconv.Itoa(page + 1)
	}
	return bson.M{"items": items, "total": total, "context": counters, "nextCursor": next}, 200
}
func taskItems(ctx context.Context, db *mongo.Database, actor string, rows []bson.M, managed []string) ([]bson.M, error) {
	ids := map[string]bool{}
	for _, row := range rows {
		if id := text(row, "communityId"); id != "" {
			ids[id] = true
		}
	}
	names, err := communityNames(ctx, db, ids)
	if err != nil {
		return nil, err
	}
	members := map[string]map[string]bool{}
	if len(ids) > 0 {
		groupIDs := slices.Collect(maps.Keys(ids))
		accepted, err := store.Find[bson.M](ctx, db.Collection("activityMembers"), bson.M{"ownerType": "community", "ownerId": bson.M{"$in": groupIDs}, "status": "accepted"}, options.Find().SetProjection(bson.M{"userId": 1, "ownerId": 1}))
		if err != nil {
			return nil, err
		}
		for _, m := range accepted {
			group := text(m, "ownerId")
			if members[group] == nil {
				members[group] = map[string]bool{}
			}
			members[group][text(m, "userId")] = true
		}
	}
	items := make([]bson.M, 0, len(rows))
	for _, row := range rows {
		group := text(row, "communityId")
		accepted := members[group]
		manage := slices.Contains(managed, group)
		if group == "" {
			accepted = map[string]bool{text(row, "ownerAccountId"): true}
			manage = row["ownerAccountId"] == actor
		}
		items = append(items, taskItem(row, names[group], accepted, manage))
	}
	return items, nil
}
func taskItem(row bson.M, name string, accepted map[string]bool, manage bool) bson.M {
	item := caseFields(row, "id communityId title description caseType audienceAll audienceAccountIds startAtIso nextDueAtIso frequency enabled createdAtIso updatedAtIso version")
	count := len(accepted)
	if row["audienceAll"] != true {
		included := map[string]bool{}
		for _, id := range accounts.ProfileStrings(row["audienceAccountIds"]) {
			if accepted[id] {
				included[id] = true
			}
		}
		count = len(included)
	}
	item["affectedCount"], item["canManage"], item["communityName"] = count, manage, name
	item["status"] = "paused"
	if row["deleted"] == true {
		item["status"] = "trash"
	} else if row["enabled"] == true {
		item["status"] = "active"
	}
	return item
}
func managedTask(ctx context.Context, db *mongo.Database, actor string, id *string, group string) (bson.M, audience, int) {
	var row bson.M
	if id != nil {
		found, err := store.One[bson.M](db.Collection(scheduled).FindOne(ctx, bson.M{"_id": store.MongoID(*id), "baseGroupId": groups.BaseIDs[1]}))
		if err != nil {
			return nil, audience{}, 503
		}
		if found == nil {
			return nil, audience{}, 404
		}
		row = *found
		group = text(row, "communityId")
		if group == "" && row["ownerAccountId"] != actor {
			return nil, audience{}, 403
		}
	}
	roster, err := loadAudience(ctx, db, group)
	if err != nil {
		return nil, roster, 503
	}
	if group != "" {
		if !roster.active || slices.Contains(groups.BaseIDs, group) {
			return nil, roster, 404
		}
		if !slices.Contains(roster.admins, actor) {
			return nil, roster, 403
		}
	}
	return row, roster, 200
}
func SaveTask(ctx context.Context, db *mongo.Database, actor string, q SaveTaskRequest) (bson.M, int) {
	at := util.ParseExactInstant(q.StartAtIso)
	if at == nil || !validFields(q.Title, q.Description, q.CaseType) || !slices.Contains([]string{"once", "monthly", "quarterly", "yearly"}, q.Frequency) {
		return nil, 400
	}
	start := at.Format(taskDate)
	group := q.CommunityID
	if strings.TrimSpace(group) == "" {
		group = ""
	}
	old, roster, status := managedTask(ctx, db, actor, q.ID, group)
	if status != 200 {
		return nil, status
	}
	if old != nil && (old["deleted"] == true || !sameVersion(old, q.Version)) {
		return nil, 409
	}
	audienceIDs := bson.A{actor}
	all := roster.id != "" && q.AudienceAll
	if roster.id != "" {
		selected, ok := roster.selectAudience(all, q.AudienceAccountIDs)
		if !ok || len(selected) == 0 {
			return nil, 400
		}
		audienceIDs = selected
		if all {
			audienceIDs = bson.A{}
		}
	}
	now := util.ISO(time.Now().UTC())
	row := maps.Clone(old)
	if old == nil {
		row = bson.M{"_id": util.UUID(), "baseGroupId": groups.BaseIDs[1], "ownerAccountId": actor, "createdAtIso": now, "enabled": true}
		if roster.id != "" {
			row["communityId"] = roster.id
		}
	}
	if old["startAtIso"] != start || old["frequency"] != q.Frequency {
		row["nextDueAtIso"] = start
	}
	row["startAtIso"], row["frequency"] = start, q.Frequency
	row["audienceAccountIds"], row["audienceAll"] = audienceIDs, all
	row["caseType"], row["title"], row["description"] = q.CaseType, strings.TrimSpace(q.Title), strings.TrimSpace(*q.Description)
	row["deleted"], row["updatedAtIso"] = false, now
	return persistTask(ctx, db, actor, row, old, roster)
}
func TaskAction(ctx context.Context, db *mongo.Database, actor, id, action string) (bson.M, int) {
	old, roster, status := managedTask(ctx, db, actor, &id, "")
	if status != 200 {
		return nil, status
	}
	allowed := action == "trash" || old["enabled"] == true && action == "pause" || old["enabled"] != true && action == "resume"
	if old["deleted"] == true {
		allowed = action == "restore"
	}
	if !allowed {
		return nil, 409
	}
	row := maps.Clone(old)
	row["deleted"], row["enabled"], row["updatedAtIso"] = action == "trash", action == "resume" || action == "restore", util.ISO(time.Now().UTC())
	return persistTask(ctx, db, actor, row, old, roster)
}
func persistTask(ctx context.Context, db *mongo.Database, actor string, row, old bson.M, roster audience) (bson.M, int) {
	_, status := saveCommunityRecord(ctx, db, scheduled, row, old, roster)
	if status != 200 {
		return nil, status
	}
	accepted := map[string]bool{}
	if roster.id == "" {
		accepted[actor] = true
	}
	for _, m := range roster.accepted {
		accepted[text(m, "userId")] = true
	}
	return taskItem(row, roster.name, accepted, true), 200
}
