package service

import (
	"context"
	"errors"
	"maps"
	"os"
	"slices"
	"strconv"
	"strings"
	"time"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	email "github.com/fssrepository/myscoutee-base/server/go/domain/email/service"
	"github.com/fssrepository/myscoutee-base/server/go/domain/notifications/api"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	platform "github.com/fssrepository/myscoutee-base/server/go/domain/platform/service"
)

func enabledTemplate(ctx context.Context, db *mongo.Database, group any, collection, key string) (bson.M, error) {
	if key == "" {
		return nil, nil
	}
	var template bson.M
	err := db.Collection(collection).FindOne(ctx, bson.M{"baseGroupId": group, "templateKey": key, "enabled": true}).Decode(&template)
	if errors.Is(err, mongo.ErrNoDocuments) {
		return nil, nil
	}
	return template, err
}

func eventVariables(task, payload bson.M, labels messageLabels, stage bool, base string) map[string]string {
	vars := map[string]string{"event_title": stageText(payload, "eventTitle"), "cta_label": labels["notification.event.open"], "cta_url": base + "/game"}
	if stage {
		vars["stage_name"] = stageText(payload, "stageName")
		vars["stage_start_at"] = stageText(payload, "stageStartAtIso")
		vars["lead_minutes"] = stageText(payload, "leadMinutes")
	} else {
		reasons := util.DistinctIDs(strings.Split(stageText(payload, "changeReasons"), ","))
		has := func(reason string) bool { return slices.Contains(reasons, reason) }
		key := ""
		if has("under-review") {
			key = "notification.event.under.review.message"
		} else if has("modified") {
			key = "notification.event.available.again.message"
		}
		summary, tone, kind := "notification.event.change.details", "info", "event-details-changed"
		switch {
		case has("deleted"):
			summary, tone, kind = "notification.event.change.deleted", "danger", "event-deleted"
		case has("under-review"):
			summary, tone, kind = key, "warning", "event-under-review"
		case has("modified"):
			summary, tone, kind = key, "success", "event-modified"
		case has("unpublished"):
			summary = "notification.event.change.unpublished"
		case has("schedule"):
			summary = "notification.event.change.schedule"
		case has("sub-events"):
			summary = "notification.event.change.stages"
		}
		vars["change_summary"] = labels[summary]
		vars["notification_message_key"] = key
		vars["notification_tone"] = tone
		vars["notification_kind"] = kind
		vars["notification_source_type"] = "event"
		vars["notification_source_id"] = stageText(task, "eventId")
		vars["notification_recipient_scope"] = util.FirstNonBlank(stageText(payload, "recipientScope"), "event-participants")
	}
	maps.DeleteFunc(vars, func(_, v string) bool { return v == "" })
	return vars
}

func sendScheduledNotification(ctx context.Context, box jobs.Outbox, user, template bson.M, vars map[string]string, rule, base string) (bool, error) {
	uid := stageText(user, "userId")
	if template == nil || uid == "" {
		return false, nil
	}
	render := func(key string) string { return strings.TrimSpace(email.RenderText(stageText(template, key), vars)) }
	title, body := render("titleTemplate"), render("bodyTemplate")
	if title == "" || body == "" {
		return false, nil
	}
	click := util.FirstNonBlank(stageText(template, "ctaPath"), "/game")
	if !strings.HasPrefix(click, "http://") && !strings.HasPrefix(click, "https://") {
		click = base + "/" + strings.TrimPrefix(click, "/")
	}
	key := stageText(template, "templateKey")
	payload := map[string]string{"ruleKey": rule, "templateKey": key, "timestampMillis": strconv.FormatInt(time.Now().UnixMilli(), 10)}
	for _, k := range []string{"productName", "product_name", "productLogoUrl", "product_logo_url", "productBrandingRevision", "product_branding_revision", "notification_tone", "notification_message_key"} {
		if vars[k] != "" {
			payload[k] = vars[k]
		}
	}
	receipt, err := box.Enqueue(ctx, api.NotificationIntent{
		Type:             util.FirstNonBlank(vars["notification_kind"], "scheduled-template"),
		EntityType:       util.FirstNonBlank(vars["notification_source_type"], "notification-template"),
		EntityID:         util.FirstNonBlank(vars["notification_source_id"], key),
		RecipientScope:   util.FirstNonBlank(vars["notification_recipient_scope"], "scheduled-user"),
		RecipientUserIDs: []string{uid}, Title: title, Body: body, ClickURL: click, IconURL: render("iconUrl"), BadgeURL: render("badgeUrl"),
		Tag: "scheduled-" + util.FirstNonBlank(rule, key), Payload: payload, CreatedUser: "notification-scheduler"})
	return receipt != nil, err
}

func templateEmail(task, user, template bson.M, vars map[string]string, now, category, actor string) bson.M {
	subject := strings.TrimSpace(email.RenderSubject(stageText(template, "subjectTemplate"), vars))
	html, _ := template["htmlTemplate"].(string)
	text, _ := template["textTemplate"].(string)
	html = email.RenderHTML(html, vars)
	text = email.RenderText(text, vars)
	if subject == "" || strings.TrimSpace(html) == "" && strings.TrimSpace(text) == "" {
		return nil
	}
	return bson.M{"syncKey": util.UUID(), "baseGroupId": task["baseGroupId"], "userId": stageText(user, "userId"), "recipientEmail": stageText(user, "email"), "recipientName": stageText(user, "name"),
		"templateKey": stageText(template, "templateKey"), "ruleKey": stageText(task, "taskKey"), "category": category, "provider": email.CurrentProviderKey(),
		"status": "PENDING", "subject": subject, "htmlBody": html, "textBody": text, "templateVariables": vars, "scheduledAt": now, "attemptCount": 0,
		"createdDate": now, "createdUser": actor, "updatedDate": now, "updatedUser": actor}
}

func (w MessageWorker) deliverEvent(ctx context.Context, task, payload bson.M, box jobs.Outbox, labels messageLabels, runID string) (taskResult, error) {
	stage := task["actionKey"] == "event.stage.reminder"
	eventID := stageText(task, "eventId")
	result := taskResult{status: "completed"}
	var ids []string
	var err error
	if !stage {
		ids = util.DistinctIDs(strings.Split(stageText(payload, "audienceUserIds"), ","))
	}
	if len(ids) == 0 && eventID != "" {
		scope := "all"
		if stage {
			scope = "accepted"
		}
		ids, err = w.Audience(ctx, box.DB, eventID, scope)
		if err != nil {
			return result, err
		}
	}
	if len(ids) == 0 {
		result.detail = labels.detail("no.audience")
		if stage {
			result.detail = labels.detail("no.stage.members")
			if eventID == "" {
				result.status, result.detail = "skipped", labels.detail("no.event")
			}
		}
		return result, nil
	}
	notification, err := enabledTemplate(ctx, box.DB, task["baseGroupId"], "notificationTemplates", stageText(task, "notificationTemplateKey"))
	if err != nil {
		return result, err
	}
	var letter bson.M
	if strings.EqualFold(os.Getenv("EMAIL_ENABLED"), "true") {
		letter, err = enabledTemplate(ctx, box.DB, task["baseGroupId"], "emailTemplates", stageText(task, "emailTemplateKey"))
		if err != nil {
			return result, err
		}
	}
	common, base, err := messageBranding(ctx, box.DB)
	if err != nil {
		return result, err
	}
	maps.Copy(common, eventVariables(task, payload, labels, stage, base))
	now := util.ISO(time.Now())
	filter := bson.M{"userId": bson.M{"$in": ids}, "status": bson.M{"$ne": "D"}, "profileStatus": bson.M{"$ne": "deleted"}}
	cursor, err := box.DB.Collection("users").Find(ctx, filter, options.Find().SetProjection(bson.M{"userId": 1, "email": 1, "name": 1}))
	if err != nil {
		return result, err
	}
	defer cursor.Close(ctx)
	var records, letters []bson.M
	for cursor.Next(ctx) {
		var user bson.M
		if err := cursor.Decode(&user); err != nil {
			return result, err
		}
		vars := maps.Clone(common)
		if name := stageText(user, "name"); name != "" {
			vars["user_name"] = name
			vars["user_first_name"], _, _ = strings.Cut(name, " ")
		}
		accepted, err := sendScheduledNotification(ctx, box, user, notification, vars, stageText(task, "taskKey"), base)
		if err != nil {
			return result, err
		}
		audit := func(channel, status, detail string) {
			records = append(records, deliveryRecord(runID, task, user, channel, status, labels.detail(detail)))
		}
		if accepted {
			result.notifications++
			result.count++
			audit("notification", "sent", "sent")
			if box.Firebase {
				continue
			}
		}
		if letter == nil || stageText(user, "email") == "" {
			if !accepted {
				result.failed++
				audit("none", "skipped", "skipped")
			}
			continue
		}
		item := templateEmail(task, user, letter, vars, now, "event", messageActor)
		if item == nil {
			result.failed++
			audit("email", "failed", "empty")
			continue
		}
		letters = append(letters, item)
		if !accepted {
			result.count++
		}
		result.emails++
		audit("email", "queued", "queued")
	}
	if err := cursor.Err(); err != nil {
		return result, err
	}
	if len(records) > 0 {
		if _, err = box.DB.Collection("scheduledMessageDeliveries").InsertMany(ctx, records); err != nil {
			return result, err
		}
	}
	if len(letters) > 0 {
		if _, err = box.DB.Collection("emailOutbox").InsertMany(ctx, letters); err != nil {
			return result, err
		}
	}
	summary := "change.summary"
	if stage {
		summary = "stage.summary"
	}
	result.detail = strings.NewReplacer("{sent}", strconv.Itoa(result.notifications), "{queued}", strconv.Itoa(result.emails), "{skipped}", strconv.Itoa(result.failed)).Replace(labels.detail(summary))
	return result, nil
}

func messageBranding(ctx context.Context, db *mongo.Database) (map[string]string, string, error) {
	branding, err := platform.Branding(ctx, db)
	if err != nil {
		return nil, "", err
	}
	base, _ := (email.Subscriptions{}).BaseURL(ctx)
	base = util.FirstNonBlank(strings.TrimRight(base, "/"), "http://localhost:4200")
	common := map[string]string{}
	common["productName"], common["product_name"] = branding.ProductName, branding.ProductName
	common["productLogoUrl"], common["product_logo_url"] = branding.LogoURL, branding.LogoURL
	revision := strconv.FormatInt(branding.Revision, 10)
	common["productBrandingRevision"], common["product_branding_revision"] = revision, revision
	return common, base, nil
}
