package service

import (
	"cmp"
	"context"
	profileapi "github.com/fssrepository/myscoutee-server/go/domain/accounts/api"
	"slices"
	"strconv"
	"strings"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-server/go/domain/groups/api"
	"github.com/fssrepository/myscoutee-server/go/domain/groups/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/groups/mapper"
)

func text(row bson.M, key string) string { s, _ := row[key].(string); return s }

func Actor(ctx context.Context, db *mongo.Database, profile bson.M) (bson.M, int) {
	if account, ok := profile["accountUserId"].(string); ok {
		var actor bson.M
		err := db.Collection("users").FindOne(ctx, bson.M{"userId": account}).Decode(&actor)
		if err != nil && err != mongo.ErrNoDocuments {
			return nil, 503
		}
		profile = actor
	}
	if text(profile, "userId") == "" {
		return nil, 401
	}
	return profile, 200
}

func memberships(ctx context.Context, db *mongo.Database, uid, id string) (map[string]bson.M, error) {
	filter := bson.M{"ownerType": "community", "userId": uid}
	if id != "" {
		filter["ownerId"] = id
	}
	rows, err := store.Find[bson.M](ctx, db.Collection("activityMembers"), filter, options.Find().SetProjection(bson.M{"ownerId": 1, "userId": 1, "status": 1, "role": 1, "requestKind": 1, "communityAction": 1, "communityActor": 1, "communityUpdates": 1, "organizerOnly": 1}))
	own := map[string]bson.M{}
	for _, m := range rows {
		if mapper.Bucket(m) != "" {
			own[text(m, "ownerId")] = m
		}
	}
	return own, err
}

func profiles(ctx context.Context, db *mongo.Database, uid string, ids []string) (map[string]bson.M, error) {
	rows, err := store.Find[bson.M](ctx, db.Collection("users"), bson.M{"accountUserId": uid, "workspaceGroupId": bson.M{"$in": ids}}, options.Find().SetProjection(bson.M{"userId": 1, "workspaceGroupId": 1, "activities": 1, "hostTier": 1, "impressions.host.unreadCount": 1, "impressions.member.unreadCount": 1, "paymentRefundsPending": 1}))
	result := map[string]bson.M{}
	for _, row := range rows {
		result[text(row, "workspaceGroupId")] = row
	}
	return result, err
}

func memberCounts(ctx context.Context, db *mongo.Database, ids []string) (map[string]mapper.Members, error) {
	cursor, err := db.Collection("activityMembers").Aggregate(ctx, bson.A{
		bson.M{"$match": bson.M{"ownerType": "community", "ownerId": bson.M{"$in": ids}, "status": "accepted"}},
		bson.M{"$group": bson.M{"_id": "$ownerId", "accepted": bson.M{"$sum": 1}, "admin": bson.M{"$max": bson.M{"$eq": bson.A{"$role", "Admin"}}}}},
	})
	if err != nil {
		return nil, err
	}
	defer cursor.Close(ctx)
	result := map[string]mapper.Members{}
	for cursor.Next(ctx) {
		var row struct {
			ID       string `bson:"_id"`
			Accepted int
			Admin    bool
		}
		if err := cursor.Decode(&row); err != nil {
			return nil, err
		}
		result[row.ID] = mapper.Members{Accepted: row.Accepted, HasAdmin: row.Admin}
	}
	return result, cursor.Err()
}

var groupBuckets = []string{"hosting", "participation", "pending", "invitations", "trash"}

func counters(actor bson.M, full bool) bson.M {
	data, _ := actor["menuCounters"].(bson.M)
	result := bson.M{}
	for _, bucket := range groupBuckets {
		key := "groups_" + bucket
		if full {
			bucket = key
		}
		result[bucket] = accounts.Count(data[key])
	}
	return result
}

func groupFilter(own map[string]bson.M, q dto.Query, id string) bson.M {
	if id != "" {
		return bson.M{"_id": id}
	}
	ids := []string{}
	for gid, m := range own {
		if q.Bucket == "explore" || mapper.Bucket(m) == q.Bucket {
			ids = append(ids, gid)
		}
	}
	filter := bson.M{"_id": bson.M{"$in": ids}}
	if q.Bucket == "explore" {
		filter = bson.M{"_id": bson.M{"$nin": ids}, "visibility": bson.M{"$in": bson.A{"public", "private"}}, "lifecycleStatus": bson.M{"$nin": bson.A{"deleted", "under-review"}}, "moderationStatus": bson.M{"$in": bson.A{nil, "accepted"}}}
	} else if q.Bucket != "trash" {
		filter["lifecycleStatus"] = bson.M{"$ne": "deleted"}
	}
	if strings.TrimSpace(q.Category) != "" {
		filter["category"] = q.Category
	}
	return filter
}

type entry struct {
	group, owner bson.M
	id           string
	distance     float64
	base         bool
}

func ordered(ctx context.Context, db *mongo.Database, actor bson.M, own map[string]bson.M, q dto.Query, id string) ([]entry, int) {
	records, err := store.Find[bson.M](ctx, db.Collection("communityGroups"), groupFilter(own, q, id))
	if err != nil {
		return nil, 503
	}
	if id != "" && (len(records) == 0 || !mapper.Visible(records[0], own[id])) {
		return nil, 404
	}
	if len(records) == 0 {
		return nil, 200
	}
	owners := []string{}
	for _, g := range records {
		owners = append(owners, text(g, "ownerUserId"))
	}
	users, err := store.Find[bson.M](ctx, db.Collection("users"), bson.M{"userId": bson.M{"$in": util.DistinctIDs(owners)}}, options.Find().SetProjection(bson.M{"userId": 1, "name": 1, "images": bson.M{"$slice": 1}, "locationCoordinates": 1}))
	if err != nil {
		return nil, 503
	}
	byID := map[string]bson.M{}
	for _, u := range users {
		byID[text(u, "userId")] = u
	}
	rows := []entry{}
	for _, g := range records {
		gid := text(g, "_id")
		owner := byID[text(g, "ownerUserId")]
		base := slices.Contains(api.BaseIDs, gid)
		if owner == nil && (id == "" || !base) {
			continue
		}
		d, ok := profileapi.Distance(owner, actor).(float64)
		if !ok {
			d = 1e100
		}
		rows = append(rows, entry{g, owner, gid, d, base})
	}
	if id != "" && len(rows) == 0 {
		return nil, 404
	}
	slices.SortFunc(rows, func(a, b entry) int {
		if a.base != b.base {
			if a.base {
				return -1
			}
			return 1
		}
		if q.Sort == "distance" {
			if n := cmp.Compare(a.distance, b.distance); n != 0 {
				return n
			}
		} else if n := strings.Compare(text(b.group, "updatedAtIso"), text(a.group, "updatedAtIso")); n != 0 {
			return n
		}
		return strings.Compare(a.id, b.id)
	})
	return rows, 200
}

func Read(ctx context.Context, db *mongo.Database, profile bson.M, q dto.Query, id string, sync bool) (bson.M, int) {
	actor, status := Actor(ctx, db, profile)
	if status != 200 {
		return nil, status
	}
	if sync && (q.KnownItems == nil || len(q.KnownItems) > 500) {
		return nil, 400
	}
	if id == "" && q.Bucket != "explore" && !slices.Contains(groupBuckets, q.Bucket) {
		return nil, 400
	}
	if strings.TrimSpace(q.Sort) == "" {
		q.Sort = "updated"
		if q.Bucket == "explore" {
			q.Sort = "distance"
		}
	}
	if q.Sort != "updated" && q.Sort != "distance" {
		return nil, 400
	}
	offset := 0
	if strings.TrimSpace(q.Cursor) != "" {
		value, err := strconv.ParseInt(q.Cursor, 10, 32)
		if err != nil || value < 0 {
			return nil, 400
		}
		offset = int(value)
	}
	uid := text(actor, "userId")
	own, err := memberships(ctx, db, uid, id)
	if err != nil {
		return nil, 503
	}
	rows, status := ordered(ctx, db, actor, own, q, id)
	if status != 200 {
		return nil, status
	}
	total := len(rows)
	limit := min(50, max(1, int(q.Limit)))
	first := min(total, offset)
	end := min(total, first+limit)
	known := map[string]string{}
	removed := []string{}
	if sync {
		present := map[string]bool{}
		for _, item := range q.KnownItems {
			known[item.ID] = item.Revision
		}
		end = min(500, len(known)+limit)
		for i, row := range rows {
			present[row.id] = true
			if row.id == q.TailID {
				end = i + 1
			}
		}
		for _, item := range q.KnownItems {
			if !present[item.ID] {
				removed = append(removed, item.ID)
				present[item.ID] = true
			}
		}
	}
	ids := []string{}
	selected := []entry{}
	for i, row := range rows {
		_, tracked := known[row.id]
		if (i >= first && i < end) || tracked {
			ids = append(ids, row.id)
			selected = append(selected, row)
		}
	}
	items := []bson.M{}
	if len(ids) > 0 {
		spaces, err := profiles(ctx, db, uid, ids)
		if err != nil {
			return nil, 503
		}
		counts, err := memberCounts(ctx, db, ids)
		if err != nil {
			return nil, 503
		}
		menu := bson.M{}
		if id != "" {
			menu = counters(actor, true)
		}
		for _, row := range selected {
			item := mapper.Group(row.group, row.owner, actor, own[row.id], spaces[row.id], counts[row.id], menu)
			if id != "" {
				return item, 200
			}
			if !sync || item["revision"] != known[row.id] {
				items = append(items, mapper.Summary(item))
			}
		}
	}
	if sync {
		return bson.M{"upserts": items, "removedIds": removed, "total": total}, 200
	}
	var next any
	if end < total {
		next = strconv.Itoa(end)
	}
	return bson.M{"items": items, "total": total, "nextCursor": next, "context": counters(actor, false)}, 200
}

func ModerationDetail(ctx context.Context, db *mongo.Database, id string) (bson.M, int) {
	group, code := actionGroup(ctx, db, id)
	if code != 200 {
		return nil, code
	}
	uid := text(group, "ownerUserId")
	owner, err := store.One[bson.M](db.Collection("users").FindOne(ctx, bson.M{"userId": uid}))
	if err != nil {
		return nil, 503
	}
	if owner == nil {
		return nil, 404
	}
	own, err := memberships(ctx, db, uid, id)
	if err != nil {
		return nil, 503
	}
	spaces, err := profiles(ctx, db, uid, []string{id})
	if err != nil {
		return nil, 503
	}
	counts, err := memberCounts(ctx, db, []string{id})
	if err != nil {
		return nil, 503
	}
	return mapper.Group(group, *owner, *owner, own[id], spaces[id], counts[id], counters(*owner, true)), 200
}
