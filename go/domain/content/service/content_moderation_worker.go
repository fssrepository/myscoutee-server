package service

import (
	"context"
	"errors"
	"strconv"
	"time"

	changes "github.com/fssrepository/myscoutee-base/server/go/common/config/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	"github.com/fssrepository/myscoutee-server/go/domain/content/dto"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

const approvalRule = "content-auto-approve"

var withheld = bson.A{"under-review", "rejected", "blocked"}

func (r ContentReview) Watch(stream *changes.Changes, registry *jobs.NotificationRuleRegistry) {
	stream.Watch(changes.Subscription{Name: approvalRule, Collections: []string{moderationItems, moderationStates, "notificationRuleConfigs"}, Fields: []string{"status", "deleted", "settings", "pending", "enabled", "timing", "scheduleSlots"}, Run: func(ctx context.Context) (time.Time, error) {
		return r.run(ctx, registry)
	}})
}

func (r ContentReview) run(ctx context.Context, registry *jobs.NotificationRuleRegistry) (time.Time, error) {
	rules, err := registry.ConfiguredGroups(ctx, approvalRule)
	if err != nil || len(rules) == 0 {
		return time.Time{}, err
	}
	// Read only outstanding intents. The scheduler may be disabled while a
	// previously committed decision still needs delivery.
	queue, err := r.DB.Collection(moderationStates).Find(ctx, bson.M{"pending.0": bson.M{"$exists": true}}, options.Find().SetProjection(bson.M{"pending": 1}))
	if err != nil {
		return time.Time{}, err
	}
	var states []moderationState
	if err = queue.All(ctx, &states); err != nil {
		return time.Time{}, err
	}
	pending := make(map[string][]bson.M, len(states))
	for _, state := range states {
		pending[state.ID] = state.Pending
	}
	if len(pending) == 0 {
		err = r.DB.Collection(moderationItems).FindOne(ctx, bson.M{"status": bson.M{"$in": withheld}, "deleted": bson.M{"$ne": true}}, options.FindOne().SetProjection(bson.M{"_id": 1})).Err()
		if err == mongo.ErrNoDocuments {
			return time.Time{}, nil
		}
		if err != nil {
			return time.Time{}, err
		}
	}
	var failure error
	for _, job := range rules {
		id, group := "global", ""
		if job.Group != nil {
			id = "group:" + *job.Group
			group = *job.Group
		}
		if err := r.runGroup(ctx, job, group, id, pending[id]); err != nil {
			failure = errors.Join(failure, err)
		}
	}
	return time.Now().Add(time.Minute), failure
}

func (r ContentReview) runGroup(ctx context.Context, job jobs.JobRule, group, id string, pending []bson.M) error {
	for _, mutation := range pending {
		if _, code := r.publish(ctx, id, mutation); code != 200 {
			return errors.New("pending content decision failed")
		}
	}
	now := time.Now()
	run, err := job.Begin(ctx, jobs.ScheduledJob, "Content approval started.", approvalRule, now)
	if err != nil || run == nil {
		return err
	}
	n, err := r.ApproveDue(ctx, group, now)
	if err != nil {
		_, finishErr := run.Finish(ctx, 0, "failed", "Content approval failed.")
		return errors.Join(err, finishErr)
	}
	_, err = run.Finish(ctx, n, "completed", "Content approval completed.")
	return err
}
func (r ContentReview) ApproveDue(ctx context.Context, group string, now time.Time) (int, error) {
	state, err := loadState(ctx, r.DB, group, false)
	if err != nil {
		return 0, err
	}
	filter := bson.M{"workspaceGroupId": moderationScope(group), "deleted": bson.M{"$ne": true}}
	sort := "_id"
	mode, actor := "disable", "content-moderation-disabled"
	if state.Settings["enabled"] == true {
		categories, _ := state.Settings["categories"].(bson.A)
		if state.Settings["autoApprove"] != true || len(categories) == 0 {
			return 0, nil
		}
		mode, actor, sort = "auto", "content-auto-approve", "submittedAtIso"
		var delay int64
		switch n := state.Settings["delayMinutes"].(type) {
		case int32:
			delay = int64(n)
		case int64:
			delay = n
		}
		filter["status"], filter["category"] = "under-review", bson.M{"$in": categories}
		filter["submittedAtIso"] = bson.M{"$lte": util.ISO(now.Add(-time.Duration(delay) * time.Minute))}
	} else {
		filter["status"] = bson.M{"$in": withheld}
	}
	rows, err := r.DB.Collection(moderationItems).Find(ctx, filter, options.Find().SetSort(bson.D{{Key: sort, Value: 1}}).SetProjection(bson.M{"version": 1}).SetLimit(100))
	if err != nil {
		return 0, err
	}
	defer rows.Close(ctx)
	changed := 0
	for rows.Next(ctx) {
		var row struct {
			ID      string `bson:"_id"`
			Version int64  `bson:"version"`
		}
		if err = rows.Decode(&row); err != nil {
			return 0, err
		}
		decision := dto.Decision{CommandID: mode + ":" + row.ID + ":" + strconv.FormatInt(row.Version, 10), ExpectedVersion: row.Version, Status: "accepted"}
		_, code := r.decide(ctx, group, row.ID, decision, dto.Reviewer{ID: actor}, mode)
		if code == 409 {
			continue
		}
		if code != 200 {
			return 0, errors.New("content approval failed")
		}
		changed++
	}
	return changed, rows.Err()
}
