package service

import (
	"context"
	"slices"
	"time"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	statusUpdates "github.com/fssrepository/myscoutee-server/go/common/config/mongo"
	groups "github.com/fssrepository/myscoutee-server/go/domain/groups/api"
)

type moderationState struct {
	ID       string                      `bson:"_id"`
	Revision int64                       `bson:"revision"`
	Settings bson.M                      `bson:"settings"`
	Counts   map[string]map[string]int64 `bson:"counts"`
	Pending  []bson.M                    `bson:"pending"`
}

func loadState(ctx context.Context, db *mongo.Database, group string, queue bool) (*moderationState, error) {
	id := "global"
	categories := []string{"asset", "event", "feed", "group"}
	if group != "" {
		id = "group:" + group
		categories = categories[:3]
	}
	state := moderationState{ID: id}
	fields := bson.M{"revision": 1, "settings": 1, "counts": 1}
	if queue {
		fields["pending"] = 1
	}
	err := db.Collection(moderationStates).FindOne(ctx, bson.M{"_id": id}, options.FindOne().SetProjection(fields)).Decode(&state)
	if err == mongo.ErrNoDocuments {
		state.Settings = bson.M{"enabled": false, "autoApprove": false, "delayMinutes": 0, "categories": categories}
		state.Counts = map[string]map[string]int64{}
	} else if err != nil {
		return nil, err
	}
	return &state, nil
}

func Snapshot(ctx context.Context, db *mongo.Database, group string) (bson.M, error) {
	state, err := loadState(ctx, db, group, false)
	if err != nil {
		return nil, err
	}
	return state.snapshot(), nil
}
func (state *moderationState) snapshot() bson.M {
	delete(state.Settings, "_class")
	var pending int64
	for _, c := range state.Counts {
		pending += c["under-review"]
	}
	return bson.M{"revision": state.Revision, "settings": state.Settings, "counts": state.Counts, "pendingCount": pending}
}

func projectGroup(ctx context.Context, db *mongo.Database, id, field string, version any, values bson.M) int {
	filter := bson.M{"_id": id, "$or": bson.A{bson.M{field: bson.M{"$lt": version}}, bson.M{field: bson.M{"$exists": false}}}}
	values[field] = version
	if _, err := db.Collection("communityGroups").UpdateOne(ctx, filter, bson.M{"$set": values, "$inc": bson.M{"version": int64(1)}}); err != nil {
		return 503
	}
	return 200
}

type refreshSource func(context.Context, *mongo.Database, string) error

func projectModeration(ctx context.Context, db *mongo.Database, item bson.M, refresh refreshSource) int {
	source, _ := item["sourceId"].(string)
	status, _ := item["status"].(string)
	if source == "" || status == "" {
		return 503
	}
	switch item["category"] {
	case "group":
		return projectGroup(ctx, db, source, "moderationVersion", item["version"], bson.M{"moderationStatus": status})
	case "asset":
		owner, _ := item["ownerUserId"].(string)
		if refresh == nil || statusUpdates.ApplyModeration(ctx, db, "assets", "assetId", source, item["version"], status) != nil || refresh(ctx, db, owner) != nil {
			return 503
		}
		return 200
	case "event":
		if refresh == nil || statusUpdates.ApplyModeration(ctx, db, "events", "sourceId", source, item["version"], status) != nil || refresh(ctx, db, source) != nil {
			return 503
		}
		return 200
	}
	return 503
}

type publication struct{ item, counts bson.M }

func applyItem(ctx context.Context, db *mongo.Database, item bson.M, refresh refreshSource) (publication, int) {
	if item["category"] == "feed" {
		counts, code := projectFeed(ctx, db, item)
		return publication{item, counts}, code
	}
	return publication{item: item}, projectModeration(ctx, db, item, refresh)
}

func publishContent(ctx context.Context, db *mongo.Database, stateID string, item bson.M, refresh refreshSource) (publication, int) {
	return commitContent(ctx, db, stateID, item, refresh, nil)
}
func commitContent(ctx context.Context, db *mongo.Database, stateID string, item bson.M, refresh refreshSource, notify func() int) (publication, int) {
	items := db.Collection(moderationItems)
	id, _ := item["_id"].(string)
	group, _ := item["workspaceGroupId"].(string)
	// An administrator may already have decided this item.
	filter := bson.M{"_id": id, "$or": bson.A{bson.M{"version": bson.M{"$lte": item["version"]}}, bson.M{"version": bson.M{"$exists": false}}}}
	if _, err := items.ReplaceOne(ctx, filter, item, options.Replace().SetUpsert(true)); err != nil && !mongo.IsDuplicateKeyError(err) {
		return publication{}, 503
	}
	result, code := applyItem(ctx, db, item, refresh)
	if code != 200 {
		return publication{}, code
	}
	if group != "" {
		snapshot, err := Snapshot(ctx, db, group)
		if err != nil {
			return publication{}, 503
		}
		if code := projectGroup(ctx, db, group, "moderationQueueRevision", snapshot["revision"], bson.M{"moderationPending": snapshot["pendingCount"]}); code != 200 {
			return publication{}, code
		}
	}
	if notify != nil {
		if code := notify(); code != 200 {
			return publication{}, code
		}
	}
	command := item["commandId"]
	_, err := db.Collection(moderationStates).UpdateOne(ctx, bson.M{"_id": stateID, "pending.commandId": command}, bson.M{"$pull": bson.M{"pending": bson.M{"commandId": command}}, "$inc": bson.M{"revision": int64(1)}})
	if err != nil {
		return publication{}, 503
	}
	return result, 200
}

func RegisterGroup(ctx context.Context, db *mongo.Database, g bson.M) int {
	source := g["_id"].(string)
	scope := ""
	switch g["groupType"] {
	case "work":
		scope = groups.BaseIDs[0]
	case "community":
		scope = groups.BaseIDs[1]
	}
	_, code := registerContent(ctx, db, "group", source, scope, g["ownerUserId"], g["name"], g["imageUrl"], nil)
	return code
}

func RegisterAsset(ctx context.Context, db *mongo.Database, asset bson.M, refresh refreshSource) int {
	id, _ := asset["assetId"].(string)
	group, _ := asset["workspaceGroupId"].(string)
	_, code := registerContent(ctx, db, "asset", id, group, asset["ownerUserId"], asset["title"], asset["imageUrl"], refresh)
	return code
}

func RegisterEvent(ctx context.Context, db *mongo.Database, event bson.M, refresh refreshSource) int {
	source, _ := event["sourceId"].(string)
	owner, _ := event["creatorUserId"].(string)
	var profile struct {
		Workspace string `bson:"workspaceGroupId"`
	}
	err := db.Collection("users").FindOne(ctx, bson.M{"userId": owner}, options.FindOne().SetProjection(bson.M{"workspaceGroupId": 1})).Decode(&profile)
	if err != nil && err != mongo.ErrNoDocuments {
		return 503
	}
	_, code := registerContent(ctx, db, "event", source, profile.Workspace, owner, event["title"], event["imageUrl"], refresh)
	return code
}

func registerContent(ctx context.Context, db *mongo.Database, category, source, scope string, owner, title, image any, refresh refreshSource) (publication, int) {
	id := category + ":" + source
	command := "submit:" + id
	for range 10 {
		state, err := loadState(ctx, db, scope, true)
		if err != nil {
			return publication{}, 503
		}
		for _, mutation := range state.Pending {
			if mutation["commandId"] == command {
				item, ok := mutation["item"].(bson.M)
				if !ok {
					return publication{}, 503
				}
				return publishContent(ctx, db, state.ID, item, refresh)
			}
		}
		var existing bson.M
		err = db.Collection(moderationItems).FindOne(ctx, bson.M{"_id": id}).Decode(&existing)
		if err == nil {
			if existing["deleted"] == true {
				return publication{}, 410
			}
			return applyItem(ctx, db, existing, refresh)
		}
		if err != mongo.ErrNoDocuments || len(state.Pending) >= 100 {
			return publication{}, 503
		}
		settings := state.Settings
		delay := settings["delayMinutes"]
		zero := delay == nil || delay == int32(0) || delay == int64(0) || delay == 0
		categories, _ := settings["categories"].(bson.A)
		status := "under-review"
		if settings["enabled"] != true || settings["autoApprove"] == true && zero && slices.Contains(categories, any(category)) {
			status = "accepted"
		}
		item := bson.M{"_id": id, "category": category, "sourceId": source, "ownerUserId": owner, "title": title, "submittedAtIso": util.ISO(time.Now()), "status": status, "version": int64(1), "commandId": command, "reviewedBy": "", "reviewedAtIso": "", "publiclyVisibleOnce": status == "accepted", "deleted": false}
		if scope != "" {
			item["workspaceGroupId"] = scope
		}
		if image != nil {
			item["imageUrl"] = image
		}
		mutation := bson.M{"commandId": command, "item": item, "adminName": "", "adminInitials": "", "message": ""}
		// Persist the intent and category count in the same revision.
		result, err := db.Collection(moderationStates).UpdateOne(ctx, bson.M{"_id": state.ID, "revision": state.Revision}, bson.M{
			"$setOnInsert": bson.M{"settings": state.Settings}, "$inc": bson.M{"revision": int64(1), "counts." + category + "." + status: int64(1)}, "$push": bson.M{"pending": mutation},
		}, options.UpdateOne().SetUpsert(state.Revision == 0))
		if mongo.IsDuplicateKeyError(err) {
			continue
		}
		if err != nil {
			return publication{}, 503
		}
		if result.MatchedCount+result.UpsertedCount > 0 {
			return publishContent(ctx, db, state.ID, item, refresh)
		}
	}
	return publication{}, 409
}

// The state revision protects both the count delta and the queued projection.
// Read it before the item so a concurrent decision forces a retry.
func removeFeed(ctx context.Context, db *mongo.Database, id, owner, scope string) (bson.M, int) {
	key := "feed:" + id
	command := "remove:" + key
	for range 10 {
		state, err := loadState(ctx, db, scope, true)
		if err != nil {
			return nil, 503
		}
		for _, pending := range state.Pending {
			item, _ := pending["item"].(bson.M)
			if item["_id"] != key {
				continue
			}
			if item["ownerUserId"] != owner {
				return nil, 403
			}
			if pending["commandId"] != command {
				return nil, 409
			}
			result, code := publishContent(ctx, db, state.ID, item, nil)
			return result.counts, code
		}
		var item bson.M
		err = db.Collection(moderationItems).FindOne(ctx, bson.M{"_id": key}).Decode(&item)
		if err == mongo.ErrNoDocuments {
			return nil, 404
		}
		if err != nil {
			return nil, 503
		}
		if item["ownerUserId"] != owner {
			return nil, 403
		}
		actual, _ := item["workspaceGroupId"].(string)
		if actual != scope {
			scope = actual
			continue
		}
		if item["deleted"] == true {
			counters, err := feedCounts(ctx, db, owner)
			if err != nil {
				return nil, 503
			}
			return counters, 200
		}
		if len(state.Pending) >= 100 {
			return nil, 503
		}
		status, ok := item["status"].(string)
		if !ok {
			return nil, 503
		}
		version := itemVersion(item)
		item["deleted"], item["version"], item["commandId"] = true, version+1, command
		item["reviewedBy"], item["reviewedAtIso"] = owner, util.ISO(time.Now())
		mutation := bson.M{"commandId": command, "item": item, "adminName": "", "adminInitials": "", "message": ""}
		updated, err := db.Collection(moderationStates).UpdateOne(ctx, bson.M{"_id": state.ID, "revision": state.Revision}, bson.M{"$inc": bson.M{"revision": int64(1), "counts.feed." + status: int64(-1)}, "$push": bson.M{"pending": mutation}})
		if err != nil {
			return nil, 503
		}
		if updated.MatchedCount > 0 {
			result, code := publishContent(ctx, db, state.ID, item, nil)
			return result.counts, code
		}
	}
	return nil, 409
}
