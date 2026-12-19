package service

import (
	"context"
	"errors"
	"log"
	"os"
	"strconv"
	"strings"
	"sync/atomic"
	"time"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	changes "github.com/fssrepository/myscoutee-base/server/go/common/config/mongo"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	platformapi "github.com/fssrepository/myscoutee-server/go/domain/platform/api"
	platform "github.com/fssrepository/myscoutee-server/go/domain/platform/service"
)

const planningRule = "promotional-email-planning"
const campaignActor = "email-planner"
const campaigns = "emailCampaignRules"

func campaignDelay(key string, defaultMs int64) time.Duration {
	ms, err := strconv.ParseInt(os.Getenv(key), 10, 64)
	if err != nil || ms <= 0 || ms > int64((1<<63-1)/time.Millisecond) {
		ms = defaultMs
	}
	return time.Duration(ms) * time.Millisecond
}
func campaignSchedule(rule bson.M) string {
	switch strings.ToLower(stageText(rule, "scheduleType")) {
	case "one_time", "one-time", "once":
		return "one_time"
	case "cron":
		return "cron"
	}
	if stageText(rule, "cronExpression") != "" {
		return "cron"
	}
	return ""
}

func nextCampaign(rule bson.M, after time.Time) *time.Time {
	var next time.Time
	switch campaignSchedule(rule) {
	case "one_time":
		return nil
	case "cron":
		expr := stageText(rule, "cronExpression")
		if expr == "" {
			return nil
		}
		zone, err := time.LoadLocation(util.FirstNonBlank(stageText(rule, "timezone"), "UTC"))
		if err != nil {
			return nil
		}
		next = nextCronAfter(expr, zone, after)
		if next.IsZero() {
			return nil
		}
	default:
		next = after.Add(max(time.Minute, campaignDelay("EMAIL_PROMOTIONS_PLANNING_DELAY_MS", 3600000)))
	}
	return &next
}

func campaignDue(rule bson.M, now time.Time) bool {
	if rule["enabled"] != true || rule["suspended"] == true || stageText(rule, "ruleKey") == "" {
		return false
	}
	last := util.ParseInstant(stageText(rule, "lastRunAtIso"))
	kind := campaignSchedule(rule)
	if kind == "one_time" {
		at := util.ParseInstant(stageText(rule, "oneTimeAtIso"))
		return last == nil && at != nil && !at.After(now)
	}
	due := util.ParseInstant(stageText(rule, "nextRunAtIso"))
	if due == nil {
		if last == nil {
			if kind != "cron" {
				return true
			}
			last = util.ParseInstant(stageText(rule, "createdDate"))
			if last == nil {
				last = &now
			}
		}
		due = nextCampaign(rule, *last)
	}
	return due != nil && !due.After(now)
}

func (w MessageWorker) WatchCampaigns(ctx context.Context, stream *changes.Changes, registry *jobs.NotificationRuleRegistry, box jobs.Outbox) {
	if !strings.EqualFold(os.Getenv("EMAIL_ENABLED"), "true") || strings.EqualFold(os.Getenv("EMAIL_PROMOTIONS_ENABLED"), "false") {
		return
	}
	delay := campaignDelay("EMAIL_PROMOTIONS_SCHEDULER_POLL_DELAY_MS", 60000)
	var revision atomic.Uint64
	present := stream.WatchPresence("email-campaign-presence", []string{campaigns}, func(ctx context.Context) (bool, error) {
		revision.Add(1)
		err := registry.DB.Collection(campaigns).FindOne(ctx, bson.M{"enabled": true}, options.FindOne().SetProjection(bson.M{"_id": 1})).Err()
		if errors.Is(err, mongo.ErrNoDocuments) {
			return false, nil
		}
		return err == nil, err
	})
	go func() {
		timer := time.NewTimer(delay)
		defer timer.Stop()
		for {
			select {
			case <-ctx.Done():
				return
			case <-timer.C:
				if present() {
					if err := w.planCampaigns(ctx, registry, box, &revision); err != nil && ctx.Err() == nil {
						log.Print("Email campaign planning failed")
					}
				}
				timer.Reset(delay)
			}
		}
	}()
}

func (w MessageWorker) planCampaigns(ctx context.Context, registry *jobs.NotificationRuleRegistry, box jobs.Outbox, revision *atomic.Uint64) error {
	groups, err := registry.ConfiguredGroups(ctx, planningRule)
	if err != nil {
		return err
	}
	labels := messageLabels(w.Labels.Bundle("en", "", "").Data)
	var failure error
	for _, job := range groups {
		now := time.Now().UTC()
		run, err := job.Begin(ctx, jobs.ScheduledJob, labels["admin.jobs.run.detail.scheduled.started"], planningRule, now)
		if err != nil {
			failure = errors.Join(failure, err)
			continue
		}
		if run == nil {
			continue
		}
		rules, err := store.Find[bson.M](ctx, registry.DB.Collection(campaigns), bson.M{"baseGroupId": job.Group, "enabled": true, "suspended": bson.M{"$ne": true}}, options.Find().SetSort(bson.D{{Key: "priority", Value: -1}, {Key: "ruleKey", Value: 1}}))
		status, summary := "completed", labels["admin.jobs.run.detail.scheduled.completed"]
		box.Group = ""
		if job.Group != nil {
			box.Group = *job.Group
		}
		for _, rule := range rules {
			if !campaignDue(rule, now) {
				continue
			}
			err = errors.Join(err, w.runCampaign(ctx, job, rule, labels, box, revision))
		}
		if err != nil {
			status, summary = "failed", labels.detail("failed")
		}
		_, finishErr := run.Finish(ctx, 0, status, summary)
		failure = errors.Join(failure, err, finishErr)
	}
	return failure
}
func (w MessageWorker) runCampaign(ctx context.Context, job jobs.JobRule, rule bson.M, labels messageLabels, box jobs.Outbox, revision *atomic.Uint64) error {
	key := stageText(rule, "ruleKey")
	filter := bson.M{"baseGroupId": job.Group, "ruleKey": key, "enabled": true, "suspended": bson.M{"$ne": true}, "lastRunAtIso": rule["lastRunAtIso"]}
	at := util.ISO(time.Now())
	start := bson.M{"running": true, "lastRunStatus": "running", "lastRunDetail": labels.detail("campaign.running"), "updatedUser": campaignActor, "updatedDate": at}
	rules := box.DB.Collection(campaigns)
	saved, err := rules.UpdateOne(ctx, filter, bson.M{"$set": start})
	if err != nil || saved.MatchedCount == 0 {
		return err
	}
	runID := util.UUID()
	if err = beginMessageRun(ctx, box.DB, runID, key, stageText(rule, "scheduleType"), at, labels.detail("campaign.started")); err != nil {
		return err
	}
	result, workErr := w.planRule(ctx, job, rule, labels, box, runID, revision)
	if workErr != nil {
		result = taskResult{status: "failed", detail: labels.detail("failed")}
	}
	now := time.Now().UTC()
	stamp := util.ISO(now)
	err = finishMessageRun(ctx, box.DB, runID, stamp, result)
	next := ""
	if due := nextCampaign(rule, now); due != nil {
		next = util.ISO(*due)
	}
	fields := bson.M{"running": false, "lastRunAtIso": stamp, "nextRunAtIso": next, "lastRunStatus": result.status, "lastRunDetail": result.detail, "lastRunCount": result.count, "updatedDate": stamp, "updatedUser": campaignActor}
	_, saveErr := rules.UpdateOne(ctx, bson.M{"baseGroupId": job.Group, "ruleKey": key, "running": true, "lastRunAtIso": rule["lastRunAtIso"]}, bson.M{"$set": fields})
	return errors.Join(workErr, err, saveErr)
}

// Fetch delivery limits in one grouped query per recipient batch.
func campaignExclusions(ctx context.Context, db *mongo.Database, rule bson.M, ids []string, now time.Time) (map[string]bool, error) {
	limit, hours := accounts.Count(rule["maxDeliveriesPerUser"]), accounts.Count(rule["cooldownHours"])
	if len(ids) == 0 || limit == 0 && hours == 0 {
		return nil, nil
	}
	filter := bson.M{"ruleKey": rule["ruleKey"], "userId": bson.M{"$in": ids}, "status": bson.M{"$ne": "FAILED"}}
	group := bson.M{"_id": "$userId", "last": bson.M{"$max": "$createdDate"}, "sent": bson.M{"$sum": bson.M{"$cond": bson.A{bson.M{"$eq": bson.A{"$status", "SENT"}}, 1, 0}}}}
	rows, err := db.Collection("emailOutbox").Aggregate(ctx, bson.A{bson.M{"$match": filter}, bson.M{"$group": group}})
	if err != nil {
		return nil, err
	}
	defer rows.Close(ctx)
	excluded := map[string]bool{}
	for rows.Next(ctx) {
		var item bson.M
		if err := rows.Decode(&item); err != nil {
			return nil, err
		}
		at := util.ParseInstant(stageText(item, "last"))
		if limit > 0 && accounts.Count(item["sent"]) >= limit || hours > 0 && at != nil && now.UnixMilli()-at.UnixMilli() < int64(hours)*3600000 {
			excluded[stageText(item, "_id")] = true
		}
	}
	return excluded, rows.Err()
}

func (w MessageWorker) planRule(ctx context.Context, job jobs.JobRule, rule bson.M, labels messageLabels, box jobs.Outbox, runID string, revision *atomic.Uint64) (taskResult, error) {
	result := taskResult{status: "completed"}
	summary := func() taskResult {
		result.count = result.notifications + result.emails
		result.detail = strings.NewReplacer("{sent}", strconv.Itoa(result.notifications), "{queued}", strconv.Itoa(result.emails), "{skipped}", strconv.Itoa(result.failed)).Replace(labels.detail("campaign.summary"))
		return result
	}
	db := box.DB
	notification, err := enabledTemplate(ctx, db, job.Group, "notificationTemplates", stageText(rule, "notificationTemplateKey"))
	if err != nil {
		return result, err
	}
	letter, err := enabledTemplate(ctx, db, job.Group, "emailTemplates", stageText(rule, "templateKey"))
	if err != nil {
		return result, err
	}
	if notification == nil && letter == nil {
		return summary(), nil
	}
	criteria, err := platformapi.WorkspaceCriteria(ctx, db, job.Group, box.Routing)
	if err != nil {
		return result, err
	}
	filter := bson.M{"workspaceGroupId": criteria}
	if id := stageText(rule, "eventId"); id != "" {
		scope := strings.ToLower(stageText(rule, "audienceScope"))
		if scope != "accepted" && scope != "pending" {
			scope = "participants"
		}
		ids, err := w.Audience(ctx, db, id, scope)
		if err != nil {
			return result, err
		}
		if len(ids) == 0 {
			return summary(), nil
		}
		filter["userId"] = bson.M{"$in": ids}
	}
	branding, base, err := messageBranding(ctx, db)
	if err != nil {
		return result, err
	}
	supported, err := platform.SupportedCountries(ctx, db)
	if err != nil {
		return result, err
	}
	countries := map[string]string{}
	for _, d := range supported {
		countries[stageText(d, "countryCode")] = stageText(d, "countryName")
	}
	projection := bson.M{"userId": 1, "email": 1, "name": 1, "city": 1, "status": 1, "profileStatus": 1, "partitionKey": 1, "completion": 1, "activities.events": 1, "activities.hosting": 1}
	if rule["requireMissingRegisteredDevice"] == true || rule["minInactiveDays"] != nil || rule["maxInactiveDays"] != nil {
		projection["devices"] = 1
	}
	cursor, err := db.Collection("users").Find(ctx, filter, options.Find().SetProjection(projection).SetBatchSize(200))
	if err != nil {
		return result, err
	}
	defer cursor.Close(ctx)
	now := time.Now().UTC()
	key := stageText(rule, "ruleKey")
	task := bson.M{"baseGroupId": job.Group, "taskKey": key, "notificationTemplateKey": rule["notificationTemplateKey"], "emailTemplateKey": rule["templateKey"]}
	active := bson.M{"baseGroupId": job.Group, "ruleKey": key, "enabled": true, "suspended": bson.M{"$ne": true}}
	var seen uint64
	checkActive := func() (bool, error) {
		seen = revision.Load()
		err := db.Collection(campaigns).FindOne(ctx, active, options.FindOne().SetProjection(bson.M{"_id": 1})).Err()
		if errors.Is(err, mongo.ErrNoDocuments) {
			return false, nil
		}
		return err == nil, err
	}
	suspended := taskResult{status: "suspended", detail: labels.detail("campaign.suspended")}
	for cursor.Next(ctx) {
		running, err := checkActive()
		if !running || err != nil {
			return suspended, err
		}
		var audits, letters, users []bson.M
		var ids []string
		for {
			var user bson.M
			if err := cursor.Decode(&user); err != nil {
				return result, err
			}
			uid := stageText(user, "userId")
			if uid != "" && qualifies(user, rule, now) {
				users = append(users, user)
			}
			if cursor.RemainingBatchLength() == 0 || !cursor.Next(ctx) {
				break
			}
		}
		type recipient struct {
			user bson.M
			vars map[string]string
		}
		var fallback []recipient
		for _, user := range users {
			if revision.Load() != seen {
				running, err = checkActive()
				if err != nil {
					return result, err
				}
				if !running {
					break
				}
			}
			vars := campaignVariables(rule, user, base, countries, branding, labels)
			accepted, err := sendScheduledNotification(ctx, box, user, notification, vars, key, base)
			if err != nil {
				return result, err
			}
			audit := func(channel, status, label string) {
				audits = append(audits, deliveryRecord(runID, task, user, channel, status, labels.detail(label)))
			}
			switch {
			case accepted:
				result.notifications++
				audit("notification", "sent", "campaign.sent")
			case letter == nil || stageText(user, "email") == "":
				result.failed++
				audit("none", "skipped", "campaign.skipped")
			default:
				fallback = append(fallback, recipient{user, vars})
				ids = append(ids, stageText(user, "userId"))
			}
		}
		if !running {
			fallback = nil
			ids = nil
		}
		notified := len(audits)
		excluded, err := campaignExclusions(ctx, db, rule, ids, now)
		if err != nil {
			return result, err
		}
		stamp := util.ISO(now)
		for _, recipient := range fallback {
			user := recipient.user
			if excluded[stageText(user, "userId")] {
				continue
			}
			item := templateEmail(task, user, letter, recipient.vars, stamp, "promotional", campaignActor)
			if item == nil {
				result.failed++
				audits = append(audits, deliveryRecord(runID, task, user, "email", "failed", labels.detail("empty")))
				continue
			}
			letters = append(letters, item)
			result.emails++
			audits = append(audits, deliveryRecord(runID, task, user, "email", "queued", labels.detail("queued")))
		}
		if running && revision.Load() != seen {
			running, err = checkActive()
			if err != nil {
				return result, err
			}
		}
		if !running {
			audits = audits[:notified]
		}
		if len(audits) > 0 {
			if _, err = db.Collection("scheduledMessageDeliveries").InsertMany(ctx, audits); err != nil {
				return result, err
			}
		}
		if !running {
			return suspended, nil
		}
		if len(letters) > 0 {
			if _, err = db.Collection("emailOutbox").InsertMany(ctx, letters); err != nil {
				return result, err
			}
		}
	}
	return summary(), cursor.Err()
}
