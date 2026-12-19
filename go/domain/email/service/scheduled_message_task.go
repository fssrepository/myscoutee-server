package service

import (
	"context"
	"errors"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"maps"
	"regexp"
	"strconv"
	"strings"
	"time"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	"github.com/fssrepository/myscoutee-server/go/domain/events/document"
	platform "github.com/fssrepository/myscoutee-server/go/domain/platform/service"
)

func TouchUserActivity(ctx context.Context, db *mongo.Database, u bson.M) error {
	id, _ := u["userId"].(string)
	if id == "" || u["status"] == "D" || u["profileStatus"] == "deleted" {
		return nil
	}
	group, err := platform.JobGroup(ctx, db, u)
	if err != nil {
		return err
	}
	now := time.Now()
	return saveRunnableTask(ctx, db, group, "user-profile-inactive-30d:"+id, "user.profile.inactivate-after-inactivity", id, now, now.Add(30*24*time.Hour), bson.M{"inactiveDays": "30"})
}

func ScheduleCaseFeedback(ctx context.Context, db *mongo.Database, group, key, snapshot string) error {
	now := time.Now()
	return saveRunnableTask(ctx, db, &group, "case-feedback:"+key, prepareFeedback, nil, now, now, bson.M{"closedCase": snapshot})
}

func saveRunnableTask(ctx context.Context, db *mongo.Database, group *string, key, action string, user any, now, due time.Time, payload bson.M) error {
	at := util.ISO(now)
	fields := bson.M{"baseGroupId": group, "actionKey": action, "userId": user, "eventId": nil, "subEventId": nil, "notificationTemplateKey": nil, "emailTemplateKey": nil,
		"dueAtIso": util.ISO(due), "status": "scheduled", "suspended": false, "pendingCounterTracked": true, "payload": payload, "updatedDate": at, "updatedUser": messageActor}
	return persistMessageTask(ctx, db, group, key, fields, false)
}
func persistMessageTask(ctx context.Context, db *mongo.Database, group *string, key string, fields bson.M, once bool) error {
	create := bson.M{"syncKey": util.UUID(), "createdDate": fields["updatedDate"], "createdUser": fields["updatedUser"]}
	filter := bson.M{"taskKey": key}
	update := bson.M{"$set": fields, "$setOnInsert": create}
	if once {
		maps.Copy(create, fields)
		delete(update, "$set")
	}
	c := db.Collection(messageTasks)
	previous, err := store.One[bson.M](c.FindOneAndUpdate(ctx, filter, update, options.FindOneAndUpdate().SetUpsert(true)))
	if mongo.IsDuplicateKeyError(err) {
		previous, err = store.One[bson.M](c.FindOneAndUpdate(ctx, filter, update))
	}
	if err != nil {
		return err
	}
	if once && previous != nil {
		old := *previous
		prevPayload, _ := old["payload"].(bson.M)
		current, _ := fields["payload"].(bson.M)
		var base any
		if group != nil {
			base = *group
		}
		if old["eventId"] != fields["eventId"] || old["createdUser"] != fields["updatedUser"] || old["baseGroupId"] != base || !maps.Equal(prevPayload, current) {
			return errors.New("conflicting lifecycle message")
		}
		return nil
	}
	if previous != nil && (*previous)["pendingCounterTracked"] == true {
		return nil
	}
	return jobs.AdjustPendingCount(ctx, db, group, "scheduled-messages", 1, "admin.jobs.rule.scheduled.messages")
}

func SuspendEventStageReminders(ctx context.Context, db *mongo.Database, id, actor, now string) error {
	return suspendInactiveStages(ctx, db, id, actor, now, nil)
}
func suspendInactiveStages(ctx context.Context, db *mongo.Database, id, actor, now string, active []string) error {
	if id == "" {
		return nil
	}
	tasks := db.Collection(messageTasks)
	filter := bson.M{"eventId": id, "actionKey": "event.stage.reminder"}
	if len(active) > 0 {
		filter["taskKey"] = bson.M{"$nin": active}
	}
	rows, err := store.Find[bson.M](ctx, tasks, filter, options.Find().SetProjection(bson.M{"_id": 1}))
	if err != nil {
		return err
	}
	for _, row := range rows {
		filter["_id"] = row["_id"]
		previous, err := store.One[bson.M](tasks.FindOneAndUpdate(ctx, filter, bson.M{"$set": bson.M{"suspended": true, "pendingCounterTracked": false, "updatedDate": now, "updatedUser": actor}}))
		if err != nil {
			return err
		}
		if previous != nil && (*previous)["pendingCounterTracked"] == true {
			var group *string
			if s, _ := (*previous)["baseGroupId"].(string); s != "" {
				group = &s
			}
			if err = jobs.AdjustPendingCount(ctx, db, group, "scheduled-messages", -1, "admin.jobs.rule.scheduled.messages"); err != nil {
				return err
			}
		}
	}
	return nil
}

var lifecycleDeliveryID = regexp.MustCompile("^[a-f0-9-]{36}$")

func ScheduleEventLifecycleChange(ctx context.Context, db *mongo.Database, id string, work bson.M) error {
	text := func(key string) string { s, _ := work[key].(string); return strings.TrimSpace(s) }
	delivery := text("id")
	if !lifecycleDeliveryID.MatchString(delivery) {
		return errors.New("invalid event delivery id")
	}
	members, ok := work["audience"].([]string)
	if !ok {
		members = accounts.ProfileStrings(work["audience"])
	}
	return scheduleEventChange(ctx, db, id, text("title"), text("actor"), members, text("notificationReason"), "event-lifecycle-changed:"+id+":"+delivery, "event-participants", true)
}

func ScheduleWatchlistChange(ctx context.Context, db *mongo.Database, id, title, actor string, watchers, reasons []string) error {
	return scheduleEventChange(ctx, db, id, title, actor, watchers, strings.Join(util.DistinctIDs(reasons), ","), "event-watchlist-definition-changed:"+id, "event-watchers", false)
}

func scheduleEventChange(ctx context.Context, db *mongo.Database, id, title, actor string, members []string, reason, key, scope string, once bool) error {
	audience := util.DistinctIDs(members)
	if id == "" || reason == "" || len(audience) == 0 {
		return nil
	}
	group, err := platform.EventJobGroup(ctx, db, id)
	if err != nil {
		return err
	}
	payload := bson.M{"audienceUserIds": strings.Join(audience, ","), "changeReasons": reason, "recipientScope": scope}
	if title = strings.TrimSpace(title); title != "" {
		payload["eventTitle"] = title
	}

	at := util.ISO(time.Now())
	const template = "event-definition-changed-v1"
	fields := bson.M{"baseGroupId": group, "actionKey": "event.definition.changed", "userId": nil, "eventId": id, "subEventId": nil, "notificationTemplateKey": template, "emailTemplateKey": template, "dueAtIso": at, "status": "scheduled", "suspended": false, "pendingCounterTracked": true, "payload": payload, "updatedDate": at, "updatedUser": util.FirstNonBlank(actor, messageActor)}
	return persistMessageTask(ctx, db, group, key, fields, once)
}

var stageSlug = regexp.MustCompile("[^a-z0-9_-]+")

func stageText(row bson.M, key string) string { s, _ := row[key].(string); return strings.TrimSpace(s) }
func stageReminderID(row bson.M, index int) string {
	if id := stageText(row, "id"); id != "" {
		return id
	}
	if slug := strings.Trim(stageSlug.ReplaceAllString(strings.ToLower(stageText(row, "name")), "-"), "-"); slug != "" {
		return slug
	}
	return "stage-" + strconv.Itoa(index+1)
}

func SyncEventStageReminders(ctx context.Context, db *mongo.Database, event bson.M, actor string) error {
	id := stageText(event, "sourceId")
	if id == "" || event["generated"] == true {
		return nil
	}
	now := time.Now()
	at := util.ISO(now)
	if status := stageText(event, "status"); (status != "" && status != "A") || stageText(event, "cancelledAtIso") != "" {
		return SuspendEventStageReminders(ctx, db, id, actor, at)
	}
	group, err := platform.EventJobGroup(ctx, db, id)
	if err != nil {
		return err
	}
	var active []string
	list, _ := event["subEvents"].(bson.A)
	for i, item := range list {
		row, _ := item.(bson.M)
		if document.IsTournamentStage(row) {
			continue
		}
		start := util.ParseInstant(stageText(row, "startAt"))
		if start == nil {
			if parent := util.ParseInstant(stageText(event, "startAtIso")); parent != nil {
				adjusted := parent.Add(time.Duration(max(0, accounts.Count(row["slotStartOffsetMinutes"]))) * time.Minute)
				start = &adjusted
			}
		}
		if start == nil || !start.After(now) {
			continue
		}
		sub := stageReminderID(row, i)
		key := "event-stage-reminder:" + id + ":" + sub
		active = append(active, key)
		occurrence := util.ISO(*start)
		completed, err := store.One[bson.M](db.Collection(messageTasks).FindOne(ctx, bson.M{"taskKey": key, "status": "completed", "payload.stageStartAtIso": occurrence}, options.FindOne().SetProjection(bson.M{"_id": 1})))
		if err != nil {
			return err
		}
		if completed != nil {
			continue
		}
		due := start.Add(-2 * time.Hour)
		if due.Before(now) {
			due = now
		}
		payload := bson.M{"stageStartAtIso": occurrence, "leadMinutes": "120"}
		if name := stageText(row, "name"); name != "" {
			payload["stageName"] = name
		}
		if title := stageText(event, "title"); title != "" {
			payload["eventTitle"] = title
		}
		const template = "event-stage-reminder-v1"
		fields := bson.M{"baseGroupId": group, "actionKey": "event.stage.reminder", "userId": nil, "eventId": id, "subEventId": sub, "notificationTemplateKey": template, "emailTemplateKey": template, "dueAtIso": util.ISO(due), "status": "scheduled", "suspended": false, "pendingCounterTracked": true, "payload": payload, "updatedDate": at, "updatedUser": util.FirstNonBlank(actor, messageActor)}
		if err = persistMessageTask(ctx, db, group, key, fields, false); err != nil {
			return err
		}
	}
	return suspendInactiveStages(ctx, db, id, actor, at, active)
}

func ScheduleEventDefinitionChange(ctx context.Context, db *mongo.Database, id, title, actor string, members, reasons []string) error {
	return scheduleEventChange(ctx, db, id, title, actor, members, strings.Join(util.DistinctIDs(reasons), ","), "event-definition-changed:"+id, "event-participants", false)
}
