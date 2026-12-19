package service

import (
	"context"
	"strings"
	"time"

	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"github.com/fssrepository/myscoutee-server/go/domain/content/dto"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

type ContentReview struct {
	DB                         *mongo.Database
	RefreshEvent, RefreshAsset refreshSource
	Notice                     func(context.Context, string, bson.M) int
}

func (r ContentReview) publish(ctx context.Context, stateID string, mutation bson.M) (bson.M, int) {
	item, ok := mutation["item"].(bson.M)
	if !ok {
		return nil, 503
	}
	var refresh refreshSource
	switch item["category"] {
	case "event":
		refresh = r.RefreshEvent
	case "asset":
		refresh = r.RefreshAsset
	}
	var send func() int
	if message, _ := mutation["message"].(string); strings.TrimSpace(message) != "" {
		send = func() int {
			uid, _ := item["ownerUserId"].(string)
			command, _ := item["commandId"].(string)
			if r.Notice == nil || uid == "" || command == "" {
				return 503
			}
			return r.Notice(ctx, uid, bson.M{"adminUserId": item["reviewedBy"], "adminName": mutation["adminName"], "adminInitials": mutation["adminInitials"], "text": message, "id": "content-moderation:" + command})
		}
	}
	result, code := commitContent(ctx, r.DB, stateID, item, refresh, send)
	return result.item, code
}

func itemVersion(item bson.M) int64 {
	switch n := item["version"].(type) {
	case int64:
		return n
	case int32:
		return int64(n)
	}
	return 0
}

func (r ContentReview) Decide(ctx context.Context, group, id string, q dto.Decision, actor dto.Reviewer) (bson.M, int) {
	result, code := r.decide(ctx, group, id, q, actor, "")
	if code != 200 {
		return nil, code
	}
	snapshot, err := Snapshot(ctx, r.DB, group)
	if err != nil {
		return nil, 503
	}
	return bson.M{"snapshot": snapshot, "item": moderationDTO(result)}, 200
}

func (r ContentReview) decide(ctx context.Context, group, id string, q dto.Decision, actor dto.Reviewer, mode string) (bson.M, int) {
	message := strings.TrimSpace(q.Message)
	if !validStatus(q.Status) || strings.TrimSpace(q.CommandID) == "" || util.Length(q.CommandID) > 100 || util.Length(message) > 1000 {
		return nil, 400
	}
	if q.Status != "rejected" && q.Status != "blocked" {
		message = ""
	}
	for range 10 {
		state, err := loadState(ctx, r.DB, group, true)
		if err != nil {
			return nil, 503
		}
		item, code := scopedItem(ctx, r.DB, group, id)
		if code != 200 {
			return nil, code
		}
		for _, pending := range state.Pending {
			row, _ := pending["item"].(bson.M)
			if row["_id"] != id {
				continue
			}
			if pending["commandId"] != q.CommandID {
				return nil, 409
			}
			return r.publish(ctx, state.ID, pending)
		}
		if item["commandId"] == q.CommandID {
			return item, 200
		}
		if itemVersion(item) != q.ExpectedVersion {
			return nil, 409
		}
		enabled := state.Settings["enabled"] == true
		if !enabled && q.Status != "accepted" || mode == "disable" && enabled {
			return nil, 409
		}
		category, _ := item["category"].(string)
		previous, _ := item["status"].(string)
		if !validCategory("", category) || !validStatus(previous) {
			return nil, 400
		}
		public := item["publiclyVisibleOnce"] == true || previous == "accepted" || previous == "blocked"
		if q.Status == "rejected" && public || q.Status == "blocked" && !public {
			return nil, 400
		}
		if len(state.Pending) >= 100 {
			return nil, 503
		}
		item["status"], item["version"], item["commandId"] = q.Status, q.ExpectedVersion+1, q.CommandID
		item["reviewedBy"], item["reviewedAtIso"] = actor.ID, util.ISO(time.Now())
		item["deleted"], item["publiclyVisibleOnce"] = false, public || q.Status == "accepted"
		mutation := bson.M{"commandId": q.CommandID, "item": item, "adminName": actor.Name, "adminInitials": actor.Initials, "message": message}
		delta := bson.M{"revision": int64(1)}
		if previous != q.Status {
			key := "counts." + category + "."
			delta[key+previous], delta[key+q.Status] = int64(-1), int64(1)
		}
		result, err := r.DB.Collection(moderationStates).UpdateOne(ctx, bson.M{"_id": state.ID, "revision": state.Revision},
			bson.M{"$inc": delta, "$push": bson.M{"pending": mutation}, "$setOnInsert": bson.M{"settings": state.Settings}},
			options.UpdateOne().SetUpsert(state.Revision == 0))
		if mongo.IsDuplicateKeyError(err) {
			continue
		}
		if err != nil {
			return nil, 503
		}
		if result.MatchedCount+result.UpsertedCount > 0 {
			return r.publish(ctx, state.ID, mutation)
		}
	}
	return nil, 409
}
