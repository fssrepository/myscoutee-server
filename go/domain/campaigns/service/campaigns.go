package service

import (
	"cmp"
	"context"
	"maps"
	"slices"
	"strconv"
	"strings"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	chat "github.com/fssrepository/myscoutee-base/server/go/domain/chat/api"
	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/mapper"
	profile "github.com/fssrepository/myscoutee-server/go/domain/accounts/api"
	"github.com/fssrepository/myscoutee-server/go/domain/accounts/repository"
	ratings "github.com/fssrepository/myscoutee-server/go/domain/affinity/service"
	campaign "github.com/fssrepository/myscoutee-server/go/domain/campaigns/mapper"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

const campaigns = "campaigns"

func Actor(ctx context.Context, db *mongo.Database, user bson.M) (bson.M, int) {
	if user == nil {
		return nil, 401
	}
	id, group := mapper.Text(user, "accountUserId"), mapper.Text(user, "workspaceGroupId")
	if id == "" || group == "" {
		return nil, 403
	}
	space, _, selected, status := repository.Workspace(ctx, db, id, group)
	if status == 503 {
		return nil, 503
	}
	if status == 404 || status == 0 && space["groupType"] != "work" {
		return nil, 403
	}
	if status != 0 {
		return nil, status
	}
	return selected, 200
}
func visible(ctx context.Context, db *mongo.Database, viewer bson.M, id string) (bson.M, int) {
	filter := bson.M{"_id": store.MongoID(id), "workspaceGroupId": viewer["workspaceGroupId"], "$or": bson.A{bson.M{"ownerUserId": viewer["userId"]}, bson.M{"status": "published"}}}
	r, err := store.One[bson.M](db.Collection(campaigns).FindOne(ctx, filter))
	if err != nil {
		return nil, 503
	}
	if r == nil {
		return nil, 404
	}
	return *r, 200
}

func visibleOwners(ctx context.Context, db *mongo.Database, viewer bson.M, ids []string) (map[string]bson.M, error) {
	out := map[string]bson.M{}
	if len(ids) == 0 {
		return out, nil
	}
	filter := bson.M{"workspaceGroupId": viewer["workspaceGroupId"], "userId": bson.M{"$in": ids}, "$or": bson.A{bson.M{"userId": viewer["userId"]}, bson.M{"profileStatus": bson.M{"$nin": bson.A{"inactive", "blocked", "deleted"}}}}}
	fields := bson.M{"userId": 1, "name": 1, "images": bson.M{"$slice": 1}, "city": 1, "locationCoordinates": 1}
	rows, err := store.Find[bson.M](ctx, db.Collection("users"), filter, options.Find().SetProjection(fields))
	for _, r := range rows {
		out[mapper.Text(r, "userId")] = r
	}
	return out, err
}
func Detail(ctx context.Context, db *mongo.Database, viewer bson.M, id string) (bson.M, int) {
	row, status := visible(ctx, db, viewer, id)
	if status != 200 {
		return nil, status
	}
	uid, owner := mapper.Text(viewer, "userId"), mapper.Text(row, "ownerUserId")
	people, err := visibleOwners(ctx, db, viewer, []string{owner})
	if err != nil {
		return nil, 503
	}
	if people[owner] == nil {
		return nil, 404
	}
	var rating ratings.CampaignRating
	if owner != uid {
		votes, _, err := ratings.CampaignEvidence(ctx, db, uid, "", []string{id})
		if err != nil {
			return nil, 503
		}
		rating = votes[id]
	}
	return campaign.Item(row, people[owner], viewer, rating), 200
}

type Query struct {
	Scope, Status, Search, Kind, Category, Sort, Cursor string
	Size                                                int
}
type candidate struct {
	id, owner, updated string
	distance           any
}

func pageBounds(cursor string, size, total int) (int, int, any, bool) {
	var start int64
	if strings.TrimSpace(cursor) != "" {
		n, err := strconv.ParseInt(cursor, 10, 32)
		if err != nil || n < 0 {
			return 0, 0, nil, false
		}
		start = n
	}
	from := min(total, int(start))
	to := min(total, from+min(50, max(1, size)))
	var next any
	if to < total {
		next = strconv.Itoa(to)
	}
	return from, to, next, true
}

// Read only the metadata needed to rank visible campaigns, then fetch the requested records in one batch.
func Page(ctx context.Context, db *mongo.Database, viewer bson.M, q Query) (bson.M, int) {
	uid := mapper.Text(viewer, "userId")
	filter := bson.M{"workspaceGroupId": viewer["workspaceGroupId"], "status": "published"}
	if q.Scope == "" || q.Scope == "own" {
		filter["ownerUserId"] = uid
		if q.Status != "" {
			filter["status"] = q.Status
		}
	} else if q.Scope == "discover" {
		filter["ownerUserId"] = bson.M{"$ne": uid}
	}
	if strings.TrimSpace(q.Kind) != "" && q.Kind != "both" {
		filter["kind"] = bson.M{"$in": bson.A{q.Kind, "both"}}
	}
	if strings.TrimSpace(q.Category) != "" {
		filter["category"] = q.Category
	}
	needle := strings.ToLower(strings.TrimSpace(q.Search))
	projection := bson.M{"ownerUserId": 1, "updatedAtIso": 1}
	if needle != "" {
		projection["title"], projection["description"] = 1, 1
	}
	c := db.Collection(campaigns)
	cursor, err := c.Find(ctx, filter, options.Find().SetProjection(projection))
	if err != nil {
		return nil, 503
	}
	defer cursor.Close(ctx)
	var meta []candidate
	ids := map[string]bool{}
	for cursor.Next(ctx) {
		var row bson.M
		if cursor.Decode(&row) != nil {
			return nil, 503
		}
		if needle != "" && !strings.Contains(strings.ToLower(mapper.Text(row, "title")+"\n"+mapper.Text(row, "description")), needle) {
			continue
		}
		owner := mapper.Text(row, "ownerUserId")
		ids[owner] = true
		meta = append(meta, candidate{id: campaign.ID(row), owner: owner, updated: mapper.Text(row, "updatedAtIso")})
	}
	if cursor.Err() != nil {
		return nil, 503
	}
	owners, err := visibleOwners(ctx, db, viewer, slices.Collect(maps.Keys(ids)))
	if err != nil {
		return nil, 503
	}
	rows := meta[:0]
	for _, r := range meta {
		if owner := owners[r.owner]; owner != nil {
			if q.Sort == "distance" {
				r.distance = profile.Distance(owner, viewer)
			}
			rows = append(rows, r)
		}
	}
	slices.SortFunc(rows, func(a, b candidate) int {
		if q.Sort == "distance" {
			da, okA := a.distance.(float64)
			db, okB := b.distance.(float64)
			if okA != okB {
				if okA {
					return -1
				}
				return 1
			}
			if order := cmp.Compare(da, db); order != 0 {
				return order
			}
		} else if a.updated != b.updated {
			return strings.Compare(b.updated, a.updated)
		}
		return strings.Compare(a.id, b.id)
	})
	from, to, next, ok := pageBounds(q.Cursor, q.Size, len(rows))
	if !ok {
		return nil, 400
	}
	selected := rows[from:to]
	items, status := pageItems(ctx, db, viewer, filter, owners, selected, nil, nil)
	if status != 200 {
		return nil, status
	}
	return bson.M{"items": items, "total": len(rows), "nextCursor": next}, 200
}
func History(ctx context.Context, db *mongo.Database, viewer bson.M, target, cursor string, size int) (bson.M, int) {
	uid := mapper.Text(viewer, "userId")
	people, err := visibleOwners(ctx, db, viewer, []string{target})
	if err != nil {
		return nil, 503
	}
	if people[target] == nil {
		return nil, 404
	}
	if _, _, _, ok := pageBounds(cursor, size, 0); !ok {
		return nil, 400
	}
	votes, dates, err := ratings.CampaignEvidence(ctx, db, uid, target, nil)
	if err != nil {
		return nil, 503
	}
	filter := bson.M{"ownerUserId": uid, "channelType": "campaign", "memberIds": bson.M{"$all": bson.A{uid, target}}}
	chats, err := store.Find[bson.M](ctx, db.Collection(chat.ChatCollection), filter, options.Find().SetProjection(bson.M{"ownerId": 1, "dateIso": 1}))
	if err != nil {
		return nil, 503
	}
	for _, r := range chats {
		id := mapper.Text(r, "ownerId")
		if date := util.ParseExactInstant(mapper.Text(r, "dateIso")); date != nil && id != "" && date.After(dates[id]) {
			dates[id] = *date
		}
	}
	keys := make([]store.MongoID, 0, len(dates))
	for id := range dates {
		keys = append(keys, store.MongoID(id))
	}
	scope := bson.M{"workspaceGroupId": viewer["workspaceGroupId"], "_id": bson.M{"$in": keys}, "$or": bson.A{bson.M{"ownerUserId": uid}, bson.M{"ownerUserId": target, "status": "published"}}}
	records, err := store.Find[bson.M](ctx, db.Collection(campaigns), scope, options.Find().SetProjection(bson.M{"ownerUserId": 1}))
	if err != nil {
		return nil, 503
	}
	rows := make([]candidate, 0, len(records))
	for _, r := range records {
		if id := campaign.ID(r); !dates[id].IsZero() {
			rows = append(rows, candidate{id: id, owner: mapper.Text(r, "ownerUserId")})
		}
	}
	slices.SortFunc(rows, func(a, b candidate) int {
		if cmp := dates[b.id].Compare(dates[a.id]); cmp != 0 {
			return cmp
		}
		return strings.Compare(a.id, b.id)
	})
	from, to, next, _ := pageBounds(cursor, size, len(rows))
	people[uid] = viewer
	items, status := pageItems(ctx, db, viewer, scope, people, rows[from:to], votes, dates)
	if status != 200 {
		return nil, status
	}
	return bson.M{"items": items, "total": len(rows), "nextCursor": next}, 200
}
func pageItems(ctx context.Context, db *mongo.Database, viewer, filter bson.M, owners map[string]bson.M, selected []candidate, votes map[string]ratings.CampaignRating, dates map[string]time.Time) ([]bson.M, int) {
	keys := make([]store.MongoID, 0, len(selected))
	pageIDs := make([]string, 0, len(selected))
	for _, m := range selected {
		keys = append(keys, store.MongoID(m.id))
		pageIDs = append(pageIDs, m.id)
	}
	items := make([]bson.M, 0, len(selected))
	if len(keys) > 0 {
		filter["_id"] = bson.M{"$in": keys}
		records, err := store.Find[bson.M](ctx, db.Collection(campaigns), filter)
		if err != nil {
			return nil, 503
		}
		index := map[string]bson.M{}
		for _, row := range records {
			index[campaign.ID(row)] = row
		}
		if votes == nil {
			votes, _, err = ratings.CampaignEvidence(ctx, db, mapper.Text(viewer, "userId"), "", pageIDs)
			if err != nil {
				return nil, 503
			}
		}
		for _, m := range selected {
			if row := index[m.id]; row != nil && row["ownerUserId"] == m.owner {
				item := campaign.Item(row, owners[m.owner], viewer, votes[m.id])
				if dates != nil {
					item = bson.M{"campaign": item, "lastInteractionAtIso": util.ISO(dates[m.id])}
				}
				items = append(items, item)
			}
		}
	}
	return items, 200
}

func ValidateEventCampaign(ctx context.Context, db *mongo.Database, user bson.M, id string) int {
	viewer, code := Actor(ctx, db, user)
	if code != 200 {
		return code
	}
	row, code := visible(ctx, db, viewer, id)
	if code != 200 {
		return code
	}
	if row["ownerUserId"] != viewer["userId"] || row["status"] != "published" {
		return 403
	}
	return 200
}
