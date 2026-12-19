package service

import (
	"context"
	"slices"
	"time"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	platform "github.com/fssrepository/myscoutee-server/go/domain/platform/service"
)

func EnsureRecomputeIndexes(ctx context.Context, db *mongo.Database) error {
	if _, err := db.Collection(configs).Indexes().CreateMany(ctx, []mongo.IndexModel{
		{Keys: bson.D{{Key: "active", Value: 1}, {Key: "version", Value: -1}}, Options: options.Index().SetName("affinity_config_active_version")},
		{Keys: bson.D{{Key: "key", Value: 1}, {Key: "version", Value: -1}}, Options: options.Index().SetName("affinity_config_key_version").SetUnique(true)},
	}); err != nil {
		return err
	}
	_, err := db.Collection("affinityRecomputeTasks").Indexes().CreateMany(ctx, []mongo.IndexModel{
		{Keys: bson.D{{Key: "taskKey", Value: 1}}, Options: options.Index().SetName("affinity_recompute_task_key").SetUnique(true)},
		{Keys: bson.D{{Key: "baseGroupId", Value: 1}, {Key: "status", Value: 1}, {Key: "availableAtIso", Value: 1}}, Options: options.Index().SetName("affinity_recompute_group_status_available")},
		{Keys: bson.D{{Key: "status", Value: 1}, {Key: "availableAtIso", Value: 1}}, Options: options.Index().SetName("affinity_recompute_task_status_available")},
		{Keys: bson.D{{Key: "leaseUntilIso", Value: 1}, {Key: "baseGroupId", Value: 1}}, Options: options.Index().SetName("affinity_recompute_running_lease").SetPartialFilterExpression(bson.M{"status": "running"})},
		{Keys: bson.D{{Key: "targetType", Value: 1}, {Key: "status", Value: 1}}, Options: options.Index().SetName("affinity_recompute_task_target_status")},
	})
	return err
}

func UserChanged(ctx context.Context, db *mongo.Database, u bson.M) error {
	return enqueueUser(ctx, db, u, "USER_CHANGED")
}

func AdminStatusChanged(ctx context.Context, db *mongo.Database, u bson.M) error {
	return enqueueUser(ctx, db, u, "ADMIN_STATUS_CHANGED")
}

func enqueueUser(ctx context.Context, db *mongo.Database, u bson.M, reason string) error {
	id, _ := u["userId"].(string)
	if id == "" {
		return nil
	}
	group, err := platform.JobGroup(ctx, db, u)
	if err != nil {
		return err
	}
	return enqueue(ctx, db, recomputeTarget{kind: "USER", id: id, actor: id, reason: reason, group: group, public: u["profileStatus"] == "public"})
}

func EventMembersChanged(ctx context.Context, db *mongo.Database, id, actor string) error {
	return eventRecompute(ctx, db, id, actor, "EVENT_MEMBERS_CHANGED")
}
func EventChanged(ctx context.Context, db *mongo.Database, id, actor string) error {
	return eventRecompute(ctx, db, id, actor, "EVENT_CHANGED")
}
func eventRecompute(ctx context.Context, db *mongo.Database, id, actor, reason string) error {
	if id == "" {
		return nil
	}
	group, err := platform.EventJobGroup(ctx, db, id)
	if err != nil {
		return err
	}
	return enqueue(ctx, db, recomputeTarget{kind: "EVENT", id: id, actor: actor, reason: reason, group: group})
}

func AssetRequestsChanged(ctx context.Context, db *mongo.Database, id, actor string) error {
	if id == "" {
		return nil
	}
	group, err := platform.AssetJobGroup(ctx, db, id)
	if err != nil {
		return err
	}
	return enqueue(ctx, db, recomputeTarget{kind: "ASSET", id: id, actor: actor, reason: "ASSET_REQUESTS_CHANGED", group: group})
}

type recomputeTarget struct {
	configDelay             int
	kind, id, actor, reason string
	group                   *string
	public                  bool
}

// Enqueue one task per target. A worker holding a lease keeps it and gets a rerun.
func enqueue(ctx context.Context, db *mongo.Database, target recomputeTarget) error {
	group, reason := target.group, target.reason
	seconds := 60
	if reason == "AFFINITY_CONFIG_CHANGED" {
		seconds = max(0, min(86400, target.configDelay))
	}
	if reason == "USER_CHANGED" || reason == "EVENT_CHANGED" || reason == "EVENT_MEMBERS_CHANGED" || reason == "ASSET_REQUESTS_CHANGED" {
		key := "default"
		if group != nil {
			key = *group
		}
		type config struct {
			Jobs struct {
				User     *int `bson:"userChangedDebounceSeconds"`
				Event    *int `bson:"eventChangedDebounceSeconds"`
				Members  *int `bson:"eventMembersChangedDebounceSeconds"`
				Requests *int `bson:"assetRequestsChangedDebounceSeconds"`
			}
		}
		cfg, err := store.One[config](db.Collection("affinityConfigs").FindOne(ctx, bson.M{"active": true, "key": key}, options.FindOne().SetProjection(bson.M{"jobs": 1})))
		if err != nil {
			return err
		}
		seconds = 300
		if reason == "EVENT_CHANGED" || reason == "ASSET_REQUESTS_CHANGED" {
			seconds = 180
		}
		if cfg != nil {
			delay := cfg.Jobs.User
			if reason == "EVENT_CHANGED" {
				delay = cfg.Jobs.Event
			} else if reason == "EVENT_MEMBERS_CHANGED" {
				delay = cfg.Jobs.Members
			} else if reason == "ASSET_REQUESTS_CHANGED" {
				delay = cfg.Jobs.Requests
			}
			if delay != nil {
				seconds = min(86400, max(0, *delay))
			}
		}
	}
	return enqueueAfter(ctx, db, target, seconds)
}
func enqueueAfter(ctx context.Context, db *mongo.Database, target recomputeTarget, seconds int) error {
	id, group, reason := target.id, target.group, target.reason
	tasks := db.Collection("affinityRecomputeTasks")
	for attempt := 0; attempt < 5; attempt++ {
		filter := bson.M{"taskKey": target.kind + ":" + id}
		previous, err := store.One[bson.M](tasks.FindOne(ctx, filter))
		if err != nil {
			return err
		}
		before := bson.M{}
		if previous != nil {
			before = *previous
			if key, ok := before["_id"].(string); ok {
				filter["_id"] = store.MongoID(key)
			} else {
				filter["_id"] = before["_id"]
			}
			filter["version"] = before["version"]
		}
		now := time.Now()
		at := util.ISO(now)
		due := util.ISO(now.Add(time.Duration(seconds) * time.Second))
		reasons, _ := before["reasons"].(bson.A)
		if !slices.Contains(reasons, any(reason)) {
			reasons = append(reasons, reason)
		}
		running := before["status"] == "running"
		if prior, ok := before["availableAtIso"].(string); ok && (running || before["status"] == "pending") && util.SortableDate(prior) > util.SortableDate(due) {
			due = prior
		}
		fields := bson.M{"reasons": reasons, "availableAtIso": due, "updatedDate": at, "updatedUser": target.actor, "pendingCounterTracked": true, "rerunRequested": running, "lastError": nil}
		if !running {
			fields["status"] = "pending"
			fields["workerId"] = nil
			fields["leaseUntilIso"] = nil
			fields["completedAtIso"] = nil
		}
		if previous == nil {
			fields["taskKey"] = filter["taskKey"]
			fields["targetType"] = target.kind
			fields["targetId"] = id
			fields["baseGroupId"] = group
			fields["createdDate"] = at
			fields["attemptCount"] = 0
			fields["version"] = int64(0)
			_, err = tasks.InsertOne(ctx, fields)
			if mongo.IsDuplicateKeyError(err) {
				continue
			}
		} else {
			updated, e := tasks.UpdateOne(ctx, filter, bson.M{"$set": fields, "$inc": bson.M{"version": int64(1)}})
			if e != nil {
				return e
			}
			if updated.MatchedCount == 0 {
				continue
			}
		}
		if err != nil || before["pendingCounterTracked"] == true {
			return err
		}
		if err = jobs.AdjustPendingCount(ctx, db, group, "affinity-recompute", 1, "admin.jobs.rule.affinity.recompute"); err != nil {
			return err
		}
		if target.kind == "EVENT" {
			for _, rule := range []string{"event-auto-inviter", "event-tournament-review", "event-counter-expiry"} {
				if err = jobs.AdjustPendingCount(ctx, db, group, rule, 1, "admin.jobs.table.affected"); err != nil {
					return err
				}
			}
		}
		if target.public {
			return jobs.AdjustPendingCount(ctx, db, group, "event-random-groups", 1, "admin.jobs.table.users")
		}
		return nil
	}
	return nil
}
