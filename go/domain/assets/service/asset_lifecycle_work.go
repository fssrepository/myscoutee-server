package service

import (
	"context"
	"errors"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"maps"
	"slices"

	notify "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/api"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	"github.com/fssrepository/myscoutee-server/go/common/delivery/lifecycle"
	affinity "github.com/fssrepository/myscoutee-server/go/domain/affinity/service"
)

// The chat and profile services use asset data, so the controller supplies them here.
type AssetLifecycleWork struct {
	Outbox   jobs.Outbox
	Project  func(context.Context, *mongo.Database, string, string, int64, bool, string) error
	Refresh  RefreshOwner
	Moderate func(context.Context, *mongo.Database, bson.M) int
}

type assetEffect struct {
	ProfileStatus bool                       `bson:"profileStatus,omitempty"`
	ID            string                     `bson:"id"`
	Revision      int64                      `bson:"revision"`
	Actor         string                     `bson:"actor"`
	Available     bool                       `bson:"available"`
	Reason        string                     `bson:"reason,omitempty"`
	Notification  *notify.NotificationIntent `bson:"notification,omitempty"`
	PreviousOwner string                     `bson:"previousOwnerUserId,omitempty"`
	CounterUsers  []string                   `bson:"counterUsers"`
}

func prepareAssetEffect(asset, patch bson.M, actor, reason string, notice *notify.NotificationIntent, users []string) error {
	pending, _ := asset["lifecycleWork"].(bson.A)
	if len(pending) >= 32 {
		return errors.New("asset lifecycle delivery pending")
	}
	effect := assetEffect{ID: util.UUID(), Revision: lifecycle.Revision(asset["version"]) + 1, Actor: actor, Available: reason == "", Reason: reason, Notification: notice, CounterUsers: util.DistinctIDs(users)}
	if next := text(patch, "ownerUserId"); next != "" && next == actor && next != text(asset, "ownerUserId") {
		effect.PreviousOwner = text(asset, "ownerUserId")
	}
	patch["lifecycleWork"] = append(slices.Clone(pending), effect)
	return nil
}

func (w AssetLifecycleWork) Deliver(ctx context.Context, db *mongo.Database, asset bson.M) error {
	box := w.Outbox
	box.Group = text(asset, "workspaceGroupId")
	id := text(asset, "assetId")
	pending, _ := asset["lifecycleWork"].(bson.A)
	for _, raw := range pending {
		work, ok := raw.(assetEffect)
		if !ok {
			data, err := bson.Marshal(raw)
			if err != nil {
				return err
			}
			if err = bson.Unmarshal(data, &work); err != nil {
				return err
			}
		}
		if work.ID == "" {
			return errors.New("missing asset lifecycle delivery id")
		}
		if work.PreviousOwner != "" {
			if _, err := db.Collection("assetRequests").UpdateMany(ctx, bson.M{"assetId": id, "ownerUserId": work.PreviousOwner}, bson.M{"$set": bson.M{"ownerUserId": work.Actor}}); err != nil {
				return err
			}
		}
		if err := w.Project(ctx, db, "asset", id, work.Revision, work.Available, work.Reason); err != nil {
			return err
		}
		if work.Notification != nil {
			if _, err := box.EnqueueOnce(ctx, "asset-lifecycle:"+work.ID, *work.Notification); err != nil {
				return err
			}
		}
		if !work.ProfileStatus {
			if err := affinity.AssetRequestsChanged(ctx, db, id, work.Actor); err != nil {
				return err
			}
		}
		for _, uid := range work.CounterUsers {
			if err := w.Refresh(ctx, db, uid); err != nil {
				return err
			}
		}
		if err := lifecycle.Complete(ctx, db.Collection("assets"), asset["_id"], work.ID); err != nil {
			return err
		}
	}
	return nil
}
func (w AssetLifecycleWork) Recovery() lifecycle.Recovery {
	return lifecycle.Recovery{Name: "AssetLifecycleWork", Collection: "assets", Projection: bson.M{"assetId": 1, "workspaceGroupId": 1, "lifecycleWork": 1}, Deliver: w.Deliver}
}

func updateAssetSnapshot(ctx context.Context, db *mongo.Database, current, patch bson.M, unset ...string) (bson.M, error) {
	filter := bson.M{"_id": current["_id"], "updatedDate": current["updatedDate"], "version": current["version"]}
	update := bson.M{"$set": patch, "$inc": bson.M{"version": int64(1)}}
	if len(unset) > 0 {
		remove := bson.M{}
		for _, key := range unset {
			remove[key] = ""
		}
		update["$unset"] = remove
	}
	result, err := db.Collection("assets").UpdateOne(ctx, filter, update)
	if err != nil || result.MatchedCount == 0 {
		return nil, err
	}
	next := maps.Clone(current)
	maps.Copy(next, patch)
	next["version"] = lifecycle.Revision(current["version"]) + 1
	for _, key := range unset {
		delete(next, key)
	}
	return next, nil
}
