package service

import (
	"context"
	"slices"
	"strings"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	assets "github.com/fssrepository/myscoutee-server/go/domain/assets/service"
	"github.com/fssrepository/myscoutee-server/go/domain/content/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/content/mapper"
	"github.com/fssrepository/myscoutee-server/go/domain/content/repository"
	events "github.com/fssrepository/myscoutee-server/go/domain/events/service"
	groups "github.com/fssrepository/myscoutee-server/go/domain/groups/api"
	community "github.com/fssrepository/myscoutee-server/go/domain/groups/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

const moderationItems = "contentModerationItems"
const moderationStates = "contentModerationState"

func validCategory(group, key string) bool {
	return key == "feed" || key == "event" || key == "asset" || key == "group" && (group == "" || slices.Contains(groups.BaseIDs, group))
}
func validStatus(status string) bool {
	return status == "under-review" || status == "rejected" || status == "blocked" || status == "accepted"
}
func moderationScope(group string) any {
	if group == "" {
		return nil
	}
	return group
}

func moderationDTO(row bson.M) bson.M {
	out := bson.M{"id": row["_id"], "deleted": row["deleted"] == true}
	for _, k := range []string{"category", "sourceId", "ownerUserId", "title", "imageUrl", "submittedAtIso", "status", "version", "commandId", "reviewedBy", "reviewedAtIso", "publiclyVisibleOnce", "workspaceGroupId"} {
		out[k] = row[k]
	}
	return out
}

func ModerationPage(ctx context.Context, db *mongo.Database, group, category, status, cursor string, size int) (bson.M, int) {
	if !validStatus(status) || category != "all" && !validCategory(group, category) {
		return nil, 400
	}
	filter := bson.M{"workspaceGroupId": moderationScope(group), "deleted": bson.M{"$ne": true}, "status": status}
	if category != "all" {
		filter["category"] = category
	}
	if strings.TrimSpace(cursor) != "" {
		filter["_id"] = bson.M{"$gt": cursor}
	}
	limit := max(1, min(50, size))
	rows, err := store.Find[bson.M](ctx, db.Collection(moderationItems), filter, options.Find().SetSort(bson.D{{Key: "_id", Value: 1}}).SetLimit(int64(limit+1)))
	if err != nil {
		return nil, 503
	}
	state, err := loadState(ctx, db, group, false)
	if err != nil {
		return nil, 503
	}
	var next any
	if len(rows) > limit {
		rows = rows[:limit]
		next = rows[limit-1]["_id"]
	}
	items := make([]bson.M, len(rows))
	for i, r := range rows {
		items[i] = moderationDTO(r)
	}
	var total int64
	for _, key := range []string{"asset", "event", "feed", "group"} {
		if category == "all" || key == category {
			total += state.Counts[key][status]
		}
	}
	return bson.M{"items": items, "nextCursor": next, "total": total, "snapshot": state.snapshot()}, 200
}

func SaveModerationSettings(ctx context.Context, db *mongo.Database, group string, q dto.SaveSettings) (bson.M, int) {
	s := q.Settings
	if s == nil || s.DelayMinutes < 0 || s.DelayMinutes > 43200 || s.Categories == nil {
		return nil, 400
	}
	categories := make([]string, 0, 4)
	for _, key := range s.Categories {
		if !validCategory(group, key) {
			return nil, 400
		}
		if !slices.Contains(categories, key) {
			categories = append(categories, key)
		}
	}
	s.Categories = categories
	id := "global"
	if group != "" {
		id = "group:" + group
	}
	var next moderationState
	// The revision predicate is the compare-and-set. Return the resulting snapshot directly.
	opt := options.FindOneAndUpdate().SetUpsert(q.ExpectedRevision == 0).SetReturnDocument(options.After).SetProjection(bson.M{"settings": 1, "counts": 1, "revision": 1})
	err := db.Collection(moderationStates).FindOneAndUpdate(ctx, bson.M{"_id": id, "revision": q.ExpectedRevision}, bson.M{"$set": bson.M{"settings": s}, "$inc": bson.M{"revision": int64(1)}, "$setOnInsert": bson.M{"counts": bson.M{}, "pending": bson.A{}}}, opt).Decode(&next)
	if err == mongo.ErrNoDocuments || mongo.IsDuplicateKeyError(err) {
		return nil, 409
	}
	if err != nil {
		return nil, 503
	}
	return next.snapshot(), 200
}

func scopedItem(ctx context.Context, db *mongo.Database, group, id string) (bson.M, int) {
	item, err := store.One[bson.M](db.Collection(moderationItems).FindOne(ctx, bson.M{"_id": id, "workspaceGroupId": moderationScope(group), "deleted": bson.M{"$ne": true}}))
	if err != nil {
		return nil, 503
	}
	if item == nil {
		return nil, 404
	}
	return *item, 200
}

func ModerationDetail(ctx context.Context, db *mongo.Database, group, id string) (any, int) {
	if group == "" && strings.HasPrefix(id, "group:") {
		return community.ModerationDetail(ctx, db, id[6:])
	}
	row, code := scopedItem(ctx, db, group, id)
	if code != 200 {
		return nil, code
	}
	source, _ := row["sourceId"].(string)
	switch row["category"] {
	case "group":
		return community.ModerationDetail(ctx, db, source)
	case "asset":
		detail, err := assets.ModerationDetail(ctx, db, source)
		if err != nil {
			return nil, 503
		}
		if detail == nil {
			return nil, 200
		}
		return detail, 200
	case "event":
		owner, _ := row["ownerUserId"].(string)
		detail, err := events.ModerationDetail(ctx, db, source, owner)
		if err != nil {
			return nil, 503
		}
		if detail == nil {
			return nil, 404
		}
		return detail, 200
	case "feed":
		post, err := store.One[bson.M](db.Collection(repository.Posts).FindOne(ctx, bson.M{"_id": source}))
		if err != nil {
			return nil, 503
		}
		if post == nil {
			return nil, 404
		}
		return mapper.FeedPost(*post, (*post)["moderationStatus"], nil), 200
	}
	return nil, 404
}
