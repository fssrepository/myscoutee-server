package service

import (
	"context"
	"errors"
	"os"
	"strconv"
	"time"

	changes "github.com/fssrepository/myscoutee-base/server/go/common/config/mongo"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	localization "github.com/fssrepository/myscoutee-base/server/go/domain/localization/service"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	accounts "github.com/fssrepository/myscoutee-server/go/domain/accounts/api"
	feedback "github.com/fssrepository/myscoutee-server/go/domain/feedback/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

const (
	messageTasks    = "scheduledMessageTasks"
	messageRuns     = "scheduledMessageRuns"
	messageActor    = "scheduled-message-task"
	auditActor      = "scheduled-message-audit"
	prepareFeedback = "case.feedback.prepare"
)

func EnsureMessageIndexes(ctx context.Context, db *mongo.Database) error {
	_, err := db.Collection(messageTasks).Indexes().CreateMany(ctx, []mongo.IndexModel{
		{Keys: bson.D{{Key: "taskKey", Value: 1}}, Options: options.Index().SetName("scheduled_message_task_key").SetUnique(true)},
		{Keys: bson.D{{Key: "syncKey", Value: 1}}, Options: options.Index().SetName("scheduled_message_task_sync_key").SetUnique(true).SetSparse(true)},
		{Keys: bson.D{{Key: "baseGroupId", Value: 1}, {Key: "status", Value: 1}, {Key: "dueAtIso", Value: 1}}, Options: options.Index().SetName("scheduled_message_group_status_due")},
		{Keys: bson.D{{Key: "status", Value: 1}, {Key: "dueAtIso", Value: 1}}, Options: options.Index().SetName("scheduled_message_task_status_due")},
		{Keys: bson.D{{Key: "actionKey", Value: 1}, {Key: "dueAtIso", Value: 1}}, Options: options.Index().SetName("scheduled_message_task_action_due")},
	})
	if err != nil {
		return err
	}
	_, err = db.Collection(messageRuns).Indexes().CreateMany(ctx, []mongo.IndexModel{{Keys: bson.D{{Key: "runId", Value: 1}}, Options: options.Index().SetName("scheduled_message_run_id").SetUnique(true)}, {Keys: bson.D{{Key: "ruleKey", Value: 1}, {Key: "startedAtIso", Value: -1}}, Options: options.Index().SetName("scheduled_message_run_rule_started")}})
	if err != nil {
		return err
	}
	_, err = db.Collection("scheduledMessageDeliveries").Indexes().CreateMany(ctx, []mongo.IndexModel{
		{Keys: bson.D{{Key: "runId", Value: 1}, {Key: "userId", Value: 1}}, Options: options.Index().SetName("scheduled_message_delivery_run_user")},
		{Keys: bson.D{{Key: "ruleKey", Value: 1}, {Key: "createdDate", Value: -1}}, Options: options.Index().SetName("scheduled_message_delivery_rule_created")},
	})
	if err != nil {
		return err
	}
	return ensureEmailIndexes(ctx, db)
}

type MessageWorker struct {
	Labels     *localization.Cache
	Inactivate accounts.AccountInactivity
	Audience   func(context.Context, *mongo.Database, string, string) ([]string, error)
}
type messageLabels map[string]string

func (messages messageLabels) detail(key string) string {
	return messages["admin.jobs.run.detail.message."+key]
}
func (w MessageWorker) Watch(stream *changes.Changes, registry *jobs.NotificationRuleRegistry, outbox jobs.Outbox) {
	stream.Watch(changes.Subscription{Name: "scheduled-messages", Collections: []string{messageTasks, "notificationRuleConfigs"}, Fields: []string{"status", "suspended", "dueAtIso", "enabled", "timing", "scheduleSlots"}, Run: func(ctx context.Context) (time.Time, error) {
		return w.Run(ctx, registry, outbox)
	}})
}

func (w MessageWorker) Run(ctx context.Context, registry *jobs.NotificationRuleRegistry, outbox jobs.Outbox) (time.Time, error) {
	rules, err := registry.ConfiguredGroups(ctx, "scheduled-messages")
	if err != nil {
		return time.Time{}, err
	}
	var next time.Time
	labels := messageLabels(w.Labels.Bundle("en", "", "").Data)
	lookahead := time.Minute
	if ms, e := strconv.ParseInt(os.Getenv("SCHEDULED_MESSAGES_WORKER_LOOKAHEAD_MS"), 10, 64); e == nil && ms > 0 && ms <= int64((1<<63-1)/time.Millisecond) {
		lookahead = time.Duration(ms) * time.Millisecond
	}
	for _, job := range rules {
		cfg, err := job.Find(ctx)
		if err != nil {
			return time.Time{}, err
		}
		if cfg == nil || cfg.Enabled == nil || !*cfg.Enabled {
			continue
		}
		now := time.Now()
		run, err := job.Begin(ctx, jobs.ScheduledJob, labels.detail("poll.started"), messageActor, now)
		if err != nil {
			return time.Time{}, err
		}
		filter := bson.M{"baseGroupId": job.Group, "status": "scheduled", "suspended": bson.M{"$ne": true}, "dueAtIso": bson.M{"$ne": nil}}
		rows, err := store.Find[bson.M](ctx, registry.DB.Collection(messageTasks), filter, options.Find().SetSort(bson.D{{Key: "dueAtIso", Value: 1}}).SetLimit(50).SetProjection(bson.M{"taskKey": 1, "dueAtIso": 1}))
		if err != nil {
			if run != nil {
				_, _ = run.Finish(ctx, 0, "failed", labels.detail("poll.failed"))
			}
			return time.Time{}, err
		}
		count := 0
		for _, row := range rows {
			due, _ := row["dueAtIso"].(string)
			if at := util.ParseExactInstant(due); at != nil && !at.After(now.Add(lookahead)) {
				count++
			}
		}
		if run != nil {
			if _, err := run.Finish(ctx, count, "completed", labels.detail("poll.completed")); err != nil {
				return time.Time{}, err
			}
		}
		outbox.Group = ""
		if job.Group != nil {
			outbox.Group = *job.Group
		}
		for _, row := range rows {
			due, _ := row["dueAtIso"].(string)
			at := util.ParseExactInstant(due)
			if at == nil {
				continue
			}
			if at.After(now) {
				wake := *at
				if wake.After(now.Add(lookahead)) {
					wake = wake.Add(-lookahead)
				}
				if next.IsZero() || wake.Before(next) {
					next = wake
				}
				break
			}
			if err := w.runMessage(ctx, job, outbox, row, labels); err != nil {
				return time.Time{}, err
			}
		}
		if len(rows) == 50 && next.IsZero() {
			next = now.Add(5 * time.Second)
		}
	}
	return next, nil
}

func (w MessageWorker) runMessage(ctx context.Context, job jobs.JobRule, outbox jobs.Outbox, due bson.M, labels messageLabels) error {
	key, _ := due["taskKey"].(string)
	if key == "" {
		return nil
	}
	cfg, err := job.Find(ctx)
	if err != nil || cfg == nil || cfg.Enabled == nil || !*cfg.Enabled {
		return err
	}
	db := job.Registry.DB
	at := util.ISO(time.Now())
	id := due["_id"]
	if v, ok := id.(string); ok {
		id = store.MongoID(v)
	}
	filter := bson.M{"_id": id, "taskKey": key, "baseGroupId": job.Group, "status": "scheduled", "suspended": bson.M{"$ne": true}, "dueAtIso": due["dueAtIso"]}
	claim := bson.M{"status": "running", "lastRunAtIso": at, "updatedDate": at, "updatedUser": messageActor}
	var task bson.M
	err = db.Collection(messageTasks).FindOneAndUpdate(ctx, filter, bson.M{"$set": claim}, options.FindOneAndUpdate().SetReturnDocument(options.After)).Decode(&task)
	if errors.Is(err, mongo.ErrNoDocuments) {
		return nil
	}
	if err != nil {
		return err
	}
	runID := util.UUID()
	err = beginMessageRun(ctx, db, runID, key, stageText(task, "actionKey"), at, labels.detail("started"))
	if err != nil {
		return err
	}
	result, workErr := w.execute(ctx, task, outbox, labels, runID)
	if workErr != nil {
		result = taskResult{status: "failed", detail: labels.detail("failed"), failed: 1}
	}
	status, detail, count := result.status, result.detail, result.count
	rescheduled := result.next != nil
	now := util.ISO(time.Now())
	finish := bson.M{"_id": filter["_id"], "status": "running"}
	if task["pendingCounterTracked"] == true {
		finish["pendingCounterTracked"] = true
	}
	fields := bson.M{"status": status, "pendingCounterTracked": rescheduled && task["pendingCounterTracked"] == true, "lastRunAtIso": now, "lastRunStatus": status, "lastRunDetail": detail, "lastRunCount": count, "updatedDate": now, "updatedUser": messageActor}
	if rescheduled {
		fields["dueAtIso"] = util.ISO(*result.next)
	}
	saved, err := db.Collection(messageTasks).UpdateOne(ctx, finish, bson.M{"$set": fields})
	if err != nil {
		return err
	}
	if !rescheduled && saved.MatchedCount > 0 && task["pendingCounterTracked"] == true {
		if err := jobs.AdjustPendingCount(ctx, db, job.Group, job.Key, -1, "admin.jobs.rule.scheduled.messages"); err != nil {
			return err
		}
	}
	return finishMessageRun(ctx, db, runID, now, result)
}

type taskResult struct {
	status, detail                       string
	count, notifications, emails, failed int
	next                                 *time.Time
}

func (w MessageWorker) execute(ctx context.Context, task bson.M, box jobs.Outbox, labels messageLabels, runID string) (taskResult, error) {
	payload, _ := task["payload"].(bson.M)
	switch task["actionKey"] {
	case prepareFeedback:
		snapshot, _ := payload["closedCase"].(string)
		count, err := feedback.PrepareSnapshot(ctx, box.DB, snapshot, box)
		return taskResult{status: "completed", detail: labels.detail("feedback"), count: count}, err
	case "user.profile.inactivate-after-inactivity":
		days, err := strconv.ParseInt(util.FirstNonBlank(stageText(payload, "inactiveDays"), stageText(payload, "inactive_days")), 10, 32)
		if err != nil {
			days = 30
		}
		outcome, err := w.Inactivate(ctx, box.DB, box.Demo, stageText(task, "userId"), max(1, int(days)), time.Now().UTC())
		if err != nil {
			return taskResult{}, err
		}
		result := taskResult{status: outcome.Status, detail: labels.detail(outcome.DetailKey), next: outcome.NextDue}
		if result.status == "completed" {
			result.count = 1
		}
		if outcome.Profile != nil {
			status := result.status
			if result.next != nil {
				status = "rescheduled"
			}
			_, err = box.DB.Collection("scheduledMessageDeliveries").InsertOne(ctx, deliveryRecord(runID, task, outcome.Profile, "action", status, result.detail))
		}
		return result, err
	case "event.stage.reminder", "event.definition.changed":
		return w.deliverEvent(ctx, task, payload, box, labels, runID)
	default:
		return taskResult{status: "failed", detail: labels.detail("unknown"), failed: 1}, nil
	}
}

func deliveryRecord(runID string, task, user bson.M, channel, status, detail string) bson.M {
	return bson.M{"runId": runID, "ruleKey": stageText(task, "taskKey"), "userId": stageText(user, "userId"), "recipientEmail": stageText(user, "email"),
		"notificationTemplateKey": stageText(task, "notificationTemplateKey"), "emailTemplateKey": stageText(task, "emailTemplateKey"),
		"channel": channel, "status": status, "detail": detail, "createdDate": util.ISO(time.Now()), "createdUser": auditActor}
}

func beginMessageRun(ctx context.Context, db *mongo.Database, runID, key, schedule, at, detail string) error {
	_, err := db.Collection(messageRuns).InsertOne(ctx, bson.M{"runId": runID, "ruleKey": key, "scheduleType": schedule, "status": "running", "startedAtIso": at, "affectedCount": 0, "notificationCount": 0, "emailQueuedCount": 0, "failedCount": 0, "detail": detail, "createdDate": at, "createdUser": auditActor, "updatedDate": at, "updatedUser": auditActor})
	return err
}
func finishMessageRun(ctx context.Context, db *mongo.Database, runID, now string, result taskResult) error {
	_, err := db.Collection(messageRuns).UpdateOne(ctx, bson.M{"runId": runID}, bson.M{"$set": bson.M{"finishedAtIso": now, "status": result.status, "detail": result.detail, "affectedCount": result.count, "notificationCount": result.notifications, "emailQueuedCount": result.emails, "failedCount": result.failed, "updatedDate": now, "updatedUser": auditActor}})
	return err
}
