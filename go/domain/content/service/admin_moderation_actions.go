package service

import (
	"cmp"
	"context"
	"strings"
	"time"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/redis"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"github.com/fssrepository/myscoutee-base/server/go/domain/administration/api"
	telemetry "github.com/fssrepository/myscoutee-base/server/go/domain/administration/service"
	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/mapper"
	notifications "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/api"
	"github.com/fssrepository/myscoutee-server/go/domain/administration/dto"
	platform "github.com/fssrepository/myscoutee-server/go/domain/platform/service"
)

type ModerationActions struct {
	Moderation
	Redis   redis.Client
	Demo    bool
	Outbox  notifications.NotificationDelivery
	Support func(context.Context, bson.M, bson.M, string) int
	Profile func(context.Context, bson.M, bool, bson.M) (bool, int)
}

func (m ModerationActions) record(ctx context.Context, key, id string) {
	telemetry.Record(ctx, m.Redis, m.Demo, m.Actor.Group, api.AdminTelemetryEvent{EventKey: key, Domain: "moderation", EntityID: id, ActorUserID: m.Actor.User.ID})
}

func (m ModerationActions) user(ctx context.Context, id string) (bson.M, int) {
	u, err := store.One[bson.M](m.DB.Collection("users").FindOne(ctx, bson.M{"userId": id}))
	if err != nil {
		return nil, 503
	}
	if u == nil {
		return bson.M{"userId": id}, 200
	}
	return *u, 200
}

func (m ModerationActions) scopeStatus(ctx context.Context, u bson.M) int {
	base, err := platform.JobGroup(ctx, m.DB, u)
	if err != nil {
		return 503
	}
	if (base == nil) != (m.Actor.Group == nil) || base != nil && *base != *m.Actor.Group {
		return 404
	}
	return 200
}

func (m ModerationActions) item(ctx context.Context, collection, id string) (bson.M, int) {
	if id == "" {
		return nil, 400
	}
	row, err := store.One[bson.M](m.DB.Collection(collection).FindOne(ctx, bson.M{"_id": store.MongoID(id)}))
	if err != nil {
		return nil, 503
	}
	if row == nil {
		return nil, 404
	}
	return *row, 200
}

func (m ModerationActions) notice(text string) bson.M {
	admin := m.Actor.User
	return bson.M{"adminUserId": admin.ID, "adminName": admin.Name, "adminInitials": admin.Initials, "text": text}
}

func (m ModerationActions) Moderate(ctx context.Context, action, id string, input dto.AdminActionRequest) int {
	id = strings.TrimSpace(id)
	if action != "unblock" {
		if id == "" {
			return 403
		}
		count, err := m.DB.Collection("userReports").CountDocuments(ctx, bson.M{"targetUserId": id}, options.Count().SetLimit(1))
		if err != nil {
			return 503
		}
		if count == 0 {
			return 403
		}
	}
	target, status := m.user(ctx, id)
	if status != 200 {
		return status
	}
	scoped := target
	var report bson.M
	if reportID := strings.TrimSpace(input.ReportID); action == "warn" && reportID != "" {
		report, status = m.item(ctx, "userReports", reportID)
		if status != 200 {
			return status
		}
		if mapper.Text(report, "targetUserId") != id {
			return 400
		}
		scoped, status = m.user(ctx, mapper.Text(report, "userId"))
		if status != 200 {
			return status
		}
	}
	if status = m.scopeStatus(ctx, scoped); status != 200 {
		return status
	}
	message := strings.TrimSpace(input.Message)
	if action == "warn" {
		notice := m.notice(cmp.Or(message, "Please update the reported behavior before your account is blocked."))
		if status = m.Support(ctx, target, notice, "warned"); status != 200 {
			return status
		}
		if report != nil {
			now := util.ISO(time.Now())
			fields := bson.M{"warnedAtIso": now, "warnedByAdminUserId": m.Actor.User.ID, "updatedDate": now, "updatedUser": m.Actor.User.ID}
			saved, err := m.DB.Collection("userReports").UpdateOne(ctx, bson.M{"_id": report["_id"], "targetUserId": id}, bson.M{"$set": fields})
			if err != nil {
				return 503
			}
			if saved.MatchedCount == 0 {
				return 404
			}
		}
		m.record(ctx, "admin.user.warned", id)
		return 200
	}
	if target["_id"] == nil {
		return 404
	}
	var notice bson.M
	if action == "block" {
		notice = m.notice(cmp.Or(message, "Your account has been blocked after moderation review. You can reply here to contact MyScoutee support and ask for a review."))
	} else if action != "unblock" {
		return 404
	}
	changed, status := m.Profile(ctx, target, action == "block", notice)
	if status == 200 && (changed || action == "unblock") {
		m.record(ctx, "admin.user."+action+"ed", id)
	}
	return status
}

// The pre-update document determines which request first closed the case.
func (m ModerationActions) Resolve(ctx context.Context, feedback bool, id string, input dto.AdminActionRequest) int {
	id = strings.TrimSpace(id)
	collection, kind := "userReports", "report"
	if feedback {
		collection, kind = "userFeedback", "feedback"
	}
	item, status := m.item(ctx, collection, id)
	if status != 200 {
		return status
	}
	userID := mapper.Text(item, "userId")
	user, status := m.user(ctx, userID)
	if status != 200 {
		return status
	}
	if status = m.scopeStatus(ctx, user); status != 200 {
		return status
	}
	resolved := input.Resolved == nil || *input.Resolved
	now := util.ISO(time.Now())
	fields := bson.M{"updatedDate": now, "updatedUser": m.Actor.User.ID}
	update := bson.M{"$set": fields}
	label := "resolved"
	if resolved {
		fields["resolvedAtIso"], fields["resolvedByAdminUserId"] = now, m.Actor.User.ID
	} else {
		label = "unresolved"
		update["$unset"] = bson.M{"resolvedAtIso": 1, "resolvedByAdminUserId": 1}
	}
	previous, err := store.One[bson.M](m.DB.Collection(collection).FindOneAndUpdate(ctx, bson.M{"_id": item["_id"], "userId": item["userId"]}, update))
	if err != nil {
		return 503
	}
	if previous == nil {
		return 404
	}
	if resolved && mapper.Text(*previous, "resolvedAtIso") == "" {
		if feedback {
			if err := m.feedbackResolved(ctx, id, userID, mapper.Text(*previous, "subject")); err != nil {
				return 503
			}
		} else {
			about := ""
			if name := mapper.Text(*previous, "handle"); name != "" {
				about = " about " + name
			}
			message := "Your report" + about + " has been reviewed by MyScoutee moderation. Thank you for helping keep MyScoutee safe."
			if status = m.Support(ctx, user, m.notice(message), "solved"); status != 200 {
				return status
			}
		}
	}
	m.record(ctx, "admin."+kind+"."+label, id)
	return 200
}

func (m ModerationActions) feedbackResolved(ctx context.Context, id, target, subject string) error {
	if target == "" {
		return nil
	}
	admin := m.Actor.User
	payload := map[string]string{"feedbackId": id, "senderUserId": admin.ID, "senderName": admin.Name, "notification_tone": "success", "notification_status_badge_fallback": "Resolved", "notification_status_badge_tone": "success"}
	suffix := ""
	if subject != "" {
		suffix = " \"" + subject + "\""
		payload["feedbackSubject"] = subject
	}
	if image := util.FirstNonBlank(admin.Images...); image != "" {
		payload["senderAvatarUrl"] = image
	}
	_, err := m.Outbox.Enqueue(ctx, notifications.NotificationIntent{
		Type: "feedback-resolved", EntityType: "feedback", EntityID: id, RecipientScope: "feedback-submitters", RecipientUserIDs: []string{target}, Title: cmp.Or(subject, "Feedback"),
		Body:     "Your feedback" + suffix + " has been reviewed by MyScoutee. Thank you for helping improve the app.",
		ClickURL: "/game", IconURL: payload["senderAvatarUrl"], BadgeURL: "/assets/logo/heart.webp", Tag: "feedback-resolved-" + id, Payload: payload, CreatedUser: admin.ID,
	})
	return err
}
