package service

import (
	"context"
	"errors"
	"maps"
	"os"
	"slices"
	"strings"
	"sync/atomic"
	"time"

	changes "github.com/fssrepository/myscoutee-base/server/go/common/config/mongo"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	localization "github.com/fssrepository/myscoutee-base/server/go/domain/localization/service"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	scope "github.com/fssrepository/myscoutee-server/go/domain/platform/api"
	platform "github.com/fssrepository/myscoutee-server/go/domain/platform/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

const recomputeRule = "affinity-recompute"
const taskCollection = "affinityRecomputeTasks"
const failedLabel = "admin.jobs.run.detail.affinity.failed"

type RecomputeWorker struct{ platform.ModelStatus }

func (w RecomputeWorker) Start(ctx context.Context, stream *changes.Changes, registry *jobs.NotificationRuleRegistry, labels *localization.Cache) {
	if strings.EqualFold(os.Getenv("AFFINITY_RECOMPUTE_ENABLED"), "false") {
		return
	}
	watch := strings.EqualFold(os.Getenv("AFFINITY_RECOMPUTE_CHANGE_STREAM_ENABLED"), "true")
	if watch {
		var changed atomic.Bool
		stream.Watch(changes.Subscription{Name: recomputeRule, Collections: []string{taskCollection, "notificationRuleConfigs"}, Fields: []string{"availableAtIso", "leaseUntilIso", "enabled", "status", "baseGroupId"}, BeforeWakeup: func() { changed.Store(true) }, Run: func(ctx context.Context) (time.Time, error) {
			worker := w
			selected, err := labels.Resolve(ctx, "en")
			if err != nil {
				return time.Time{}, err
			}
			worker.Labels = selected.Bundle("en", "", "").Data
			return worker.run(ctx, registry, false, changed.Swap(false))
		}})
	}
	if !watch || strings.EqualFold(os.Getenv("AFFINITY_RECOMPUTE_CHANGE_STREAM_FALLBACK_POLL_ENABLED"), "true") {
		go func() {
			ticker := time.NewTicker(time.Second)
			defer ticker.Stop()
			for {
				select {
				case <-ctx.Done():
					return
				case now := <-ticker.C:
					if registry.DB.Collection(taskCollection).FindOne(ctx, dueTasks(util.ISO(now)), options.FindOne().SetProjection(bson.M{"_id": 1})).Err() != nil {
						continue
					}
					worker := w
					selected, err := labels.Resolve(ctx, "en")
					if err != nil {
						continue
					}
					worker.Labels = selected.Bundle("en", "", "").Data
					_, _ = worker.run(ctx, registry, true, false)
				}
			}
		}()
	}
}
func (w RecomputeWorker) run(ctx context.Context, registry *jobs.NotificationRuleRegistry, scheduled, changed bool) (time.Time, error) {
	rules, err := registry.ConfiguredGroups(ctx, recomputeRule)
	if err != nil {
		return time.Time{}, err
	}
	var earliest time.Time
	for _, job := range rules {
		next, e := w.runGroup(ctx, job, scheduled, changed)
		if e != nil {
			m := recomputeCounters(registry.Demo, job.Group)
			if !scheduled {
				m.Lock()
				m.values.changeStreamErrors++
				m.Unlock()
			}
			err = errors.Join(err, e)
		}
		if !next.IsZero() && (earliest.IsZero() || next.Before(earliest)) {
			earliest = next
		}
	}
	return earliest, err
}

func dueTasks(stamp string) bson.M {
	return bson.M{"$or": bson.A{
		bson.M{"status": "pending", "availableAtIso": bson.M{"$lte": stamp}},
		bson.M{"status": "running", "leaseUntilIso": bson.M{"$gt": "", "$lte": stamp}},
	}}
}

// Read the next queue and lease deadlines in one round trip. The final sort sees at most two rows.
func nextTask(ctx context.Context, tasks *mongo.Collection, group *string) (*bson.M, error) {
	cursor, err := tasks.Aggregate(ctx, bson.A{
		bson.M{"$match": bson.M{"baseGroupId": group, "status": "pending"}},
		bson.M{"$sort": bson.M{"availableAtIso": 1}},
		bson.M{"$limit": 1},
		bson.M{"$project": bson.M{"availableAtIso": 1}},
		bson.M{"$unionWith": bson.M{"coll": taskCollection, "pipeline": bson.A{
			bson.M{"$match": bson.M{"baseGroupId": group, "status": "running", "leaseUntilIso": bson.M{"$gt": ""}}},
			bson.M{"$sort": bson.M{"leaseUntilIso": 1}},
			bson.M{"$limit": 1},
			bson.M{"$project": bson.M{"availableAtIso": "$leaseUntilIso"}},
		}}},
		bson.M{"$sort": bson.M{"availableAtIso": 1}},
		bson.M{"$limit": 1},
	})
	if err != nil {
		return nil, err
	}
	defer cursor.Close(ctx)
	if !cursor.Next(ctx) {
		return nil, cursor.Err()
	}
	var row bson.M
	if err := cursor.Decode(&row); err != nil {
		return nil, err
	}
	return &row, nil
}

func (w RecomputeWorker) runGroup(ctx context.Context, job jobs.JobRule, scheduled, changed bool) (time.Time, error) {
	now := time.Now()
	m := recomputeCounters(w.Outbox.Demo, job.Group)
	if scheduled {
		if due, err := job.Due(ctx, now); err != nil || !due {
			return time.Time{}, err
		}
	}
	first, err := nextTask(ctx, w.Outbox.DB.Collection(taskCollection), job.Group)
	if err != nil {
		return time.Time{}, err
	}
	var at time.Time
	if first != nil {
		at, _ = time.Parse(time.RFC3339Nano, field(*first, "availableAtIso"))
	}
	mode := jobs.ScheduledJob
	if !scheduled {
		m.wakeup(at, now, changed)
		mode = jobs.QueuedJob
	}
	if first == nil || at.After(now) {
		return at, nil
	}
	run, err := job.Begin(ctx, mode, w.Labels["admin.jobs.run.detail.scheduled.starting"], recomputeRule, now)
	if err != nil || run == nil {
		return now.Add(5 * time.Second), err
	}
	count, err := w.Process(ctx, job.Group, now, scheduled)
	if err != nil {
		_, endErr := run.Finish(ctx, 0, "failed", w.Labels[failedLabel])
		return time.Time{}, errors.Join(err, endErr)
	}
	_, err = run.Finish(ctx, count, "completed", w.Labels["admin.jobs.run.detail.affinity.completed"])
	return time.Time{}, err
}

func debounce(cfg bson.M, kind string) int {
	key, seconds := "", 60
	switch kind {
	case "USER":
		key, seconds = "userChangedDebounceSeconds", 300
	case "EVENT":
		key, seconds = "eventChangedDebounceSeconds", 180
	case "ASSET":
		key, seconds = "assetChangedDebounceSeconds", 180
	case "CONFIG":
		key, seconds = "configChangedDebounceSeconds", 900
	}
	return min(86400, max(0, int(number(object(cfg["jobs"])[key], float64(seconds)))))
}

func (w RecomputeWorker) Process(ctx context.Context, group *string, now time.Time, scheduled bool) (int, error) {
	db := w.Outbox.DB
	meter := recomputeCounters(w.Outbox.Demo, group)
	if !meter.running.CompareAndSwap(false, true) {
		meter.Lock()
		meter.values.busySkips++
		meter.Unlock()
		return 0, nil
	}
	defer meter.running.Store(false)
	key := "default"
	if group != nil {
		key = *group
	}
	cfg, err := scoringConfigForKey(ctx, db, key, bson.M{"jobs": 1, "absolute": 1, "boost": 1})
	if err != nil {
		return 0, err
	}
	settings := object(cfg["jobs"])
	limit := min(10000, max(1, int64(number(settings["batchSize"], 50))))
	lease := time.Duration(min(86400, max(1, int(number(settings["leaseDurationSeconds"], 600))))) * time.Second
	start := time.Now()
	stamp := util.ISO(now)
	tasks := db.Collection(taskCollection)
	filter := dueTasks(stamp)
	filter["baseGroupId"] = group
	due, err := store.Find[bson.M](ctx, tasks, filter, options.Find().SetSort(bson.M{"availableAtIso": 1}).SetLimit(limit).SetProjection(bson.M{"targetType": 1, "targetId": 1, "availableAtIso": 1, "updatedDate": 1, "createdDate": 1}))
	if err != nil {
		return 0, err
	}
	read := time.Since(start)
	leased := due
	defer func() { meter.record(scheduled, read, time.Since(start), len(due), leased, now) }()
	if len(due) == 0 {
		return 0, nil
	}
	token := "affinity-worker-" + util.UUID()
	var ids bson.A
	for _, row := range due {
		ids = append(ids, store.MongoID(rateID(row)))
	}
	filter["_id"] = bson.M{"$in": ids}
	claim, err := tasks.UpdateMany(ctx, filter, bson.M{"$set": bson.M{"status": "running", "leaseUntilIso": util.ISO(now.Add(lease)), "workerId": token, "updatedDate": stamp, "updatedUser": token}, "$inc": bson.M{"attemptCount": 1, "version": int64(1)}})
	if err != nil {
		leased = nil
		return 0, err
	}
	if claim.MatchedCount != int64(len(due)) {
		leased, err = store.Find[bson.M](ctx, tasks, bson.M{"_id": filter["_id"], "workerId": token})
		if err != nil {
			return 0, err
		}
	}
	var order []string
	batches := map[string][]bson.M{}
	for _, row := range leased {
		k := field(row, "targetType")
		if batches[k] == nil {
			order = append(order, k)
		}
		batches[k] = append(batches[k], row)
	}
	m := maintenance{db: db, cfg: cfg}
	var result error
	for _, kind := range order {
		batch := batches[kind]
		var ids []string
		for _, t := range batch {
			ids = append(ids, field(t, "targetId"))
		}
		failure := w.processBatch(ctx, group, &m, kind, util.DistinctIDs(ids), token)
		err = w.finish(ctx, group, token, batch, debounce(cfg, kind), failure != nil)
		result = errors.Join(result, err, failure)
	}
	return len(leased), result
}

func (w RecomputeWorker) processBatch(ctx context.Context, group *string, m *maintenance, kind string, ids []string, token string) error {
	if len(ids) == 0 {
		return nil
	}
	var err error
	if (kind == "EVENT" || kind == "CONFIG") && m.scope == nil {
		m.scope, err = scope.WorkspaceCriteria(ctx, m.db, group, w.Outbox.Routing)
		if err != nil {
			return err
		}
	}
	queue := func(kind, reason, actor string, targets []string) error {
		for _, id := range targets {
			delay := debounce(m.cfg, kind)
			if reason == "AFFINITY_CONFIG_CHANGED" {
				delay = debounce(m.cfg, "CONFIG")
			}
			err = enqueueAfter(ctx, m.db, recomputeTarget{kind: kind, id: id, group: group, reason: reason, actor: actor}, delay)
			if err != nil {
				return err
			}
		}
		return nil
	}
	var users map[string]participantScore
	var events, assets []string
	switch kind {
	case "USER":
		targets, err := w.Apply(ctx, ids)
		if err != nil {
			return err
		}
		if targets.Conflict {
			if err = queue("USER", "ADMIN_STATUS_CHANGED", token, ids); err != nil {
				return err
			}
		}
		if _, err = m.people(ctx, ids, false); err != nil {
			return err
		}
		key := "default"
		if group != nil {
			key = *group
		}
		delays := map[string]int{key: debounce(m.cfg, "USER")}
		for _, kind := range []string{"EVENT", "ASSET"} {
			items := targets.Events
			if kind == "ASSET" {
				items = targets.Assets
			}
			for id, dep := range items {
				key := "default"
				if dep.Group != nil {
					key = *dep.Group
				}
				if _, ok := delays[key]; !ok {
					cfg, err := scoringConfigForKey(ctx, m.db, key, bson.M{"jobs": 1})
					if err != nil {
						return err
					}
					delays[key] = debounce(cfg, "USER")
				}
				if err := enqueueAfter(ctx, m.db, recomputeTarget{kind: kind, id: id, group: dep.Group, actor: dep.Actor, reason: "USER_CHANGED"}, delays[key]); err != nil {
					return err
				}
			}
		}
		return nil
	case "CONFIG":
		users, err = m.people(ctx, nil, true)
		if err != nil {
			return err
		}
		events, err = m.events(ctx, nil, users)
		if err == nil {
			assets, err = m.assets(ctx, slices.Collect(maps.Keys(users)), users)
		}
	case "EVENT":
		events, err = m.events(ctx, ids, nil)
	case "ASSET":
		assets, err = m.assets(ctx, ids, nil)
	}
	if err != nil {
		return err
	}
	ev, asset := "EVENT_CHANGED", "ASSET_CHANGED"
	if kind == "CONFIG" {
		ev, asset = "AFFINITY_CONFIG_CHANGED", "AFFINITY_CONFIG_CHANGED"
	}
	if err = queue("EVENT", ev, token, events); err != nil {
		return err
	}
	return queue("ASSET", asset, token, assets)
}

func (w RecomputeWorker) finish(ctx context.Context, group *string, token string, tasks []bson.M, seconds int, failed bool) error {
	ids := make(bson.A, 0, len(tasks))
	for _, t := range tasks {
		ids = append(ids, store.MongoID(rateID(t)))
	}
	db := w.Outbox.DB
	now := time.Now()
	at := util.ISO(now)
	base := bson.M{"workerId": nil, "leaseUntilIso": nil, "updatedDate": at, "updatedUser": token, "rerunRequested": false}
	q := bson.M{"_id": bson.M{"$in": ids}, "workerId": token, "status": "running", "baseGroupId": group}
	c := db.Collection(taskCollection)
	complete := maps.Clone(base)
	complete["pendingCounterTracked"] = false
	if failed {
		complete["status"] = "failed"
		complete["lastError"] = w.Labels[failedLabel]
	} else {
		complete["status"] = "done"
		complete["completedAtIso"] = at
	}
	q["rerunRequested"] = bson.M{"$ne": true}
	q["pendingCounterTracked"] = true
	result, err := c.UpdateMany(ctx, q, bson.M{"$set": complete, "$inc": bson.M{"version": int64(1)}})
	if err != nil {
		return err
	}
	if n := int(result.MatchedCount); n > 0 {
		err = jobs.AdjustPendingCount(ctx, db, group, recomputeRule, -n, "admin.jobs.rule.affinity.recompute")
		if n == len(ids) {
			return err
		}
	}
	// A write that raced the lease sets rerunRequested and keeps its pending counter.
	delete(q, "pendingCounterTracked")
	delete(q, "rerunRequested")
	pending := maps.Clone(base)
	pending["status"] = "pending"
	pending["availableAtIso"] = util.ISO(now.Add(time.Duration(seconds) * time.Second))
	pending["completedAtIso"] = nil
	_, endErr := c.UpdateMany(ctx, q, mongo.Pipeline{bson.D{{Key: "$replaceWith", Value: bson.M{"$mergeObjects": bson.A{"$$ROOT", bson.M{"$cond": bson.A{"$rerunRequested", bson.M{"$literal": pending}, bson.M{"$literal": complete}}}, bson.M{"version": bson.M{"$add": bson.A{"$version", 1}}}}}}}})
	return errors.Join(err, endErr)
}
