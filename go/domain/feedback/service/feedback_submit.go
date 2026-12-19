package service

import (
	"cmp"
	"context"
	"strings"
	"time"
	"unicode/utf8"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	notify "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/api"
	"github.com/fssrepository/myscoutee-server/go/domain/access/security"
	affinity "github.com/fssrepository/myscoutee-server/go/domain/affinity/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

type FeedbackSubmission struct {
	UserID   string `json:"userId"`
	Feedback struct {
		EventID     string `json:"eventId"`
		SubmittedAt string `json:"submittedAtIso"`
		Cards       []struct {
			ID        string   `json:"id"`
			Kind      string   `json:"kind"`
			TargetID  string   `json:"targetUserId"`
			Role      string   `json:"targetRole"`
			Primary   string   `json:"answerPrimary"`
			Secondary string   `json:"answerSecondary"`
			Comment   string   `json:"eventComment"`
			Traits    []string `json:"selectedTraitIds"`
		} `json:"cards"`
	} `json:"feedback"`
}

func saveAnswers(ctx context.Context, db *mongo.Database, user, id, stamp string, answers []bson.M) error {
	writes := make([]mongo.WriteModel, 0, len(answers))
	for _, answer := range answers {
		filter := bson.M{"viewerUserId": user, "eventId": id, "cardId": answer["cardId"]}
		insert := bson.M{"syncKey": util.UUID(), "createdUser": user, "createdDate": stamp}
		writes = append(writes, mongo.NewUpdateOneModel().SetFilter(filter).SetUpdate(bson.M{"$set": answer, "$setOnInsert": insert}).SetUpsert(true))
	}
	_, err := db.Collection("feedbackAnswers").BulkWrite(ctx, writes)
	return err
}

func Submit(ctx context.Context, db *mongo.Database, profile bson.M, req FeedbackSubmission, outbox notify.NotificationDelivery) (bson.M, int) {
	user, id := text(profile, "userId"), strings.TrimSpace(req.Feedback.EventID)
	if id == "" || user == "" {
		return nil, 400
	}
	if requested := strings.TrimSpace(req.UserID); requested != "" && requested != user {
		return nil, 403
	}
	allowed, err := security.EventMemberAllowed(ctx, db, "feedback.submit", id, profile)
	if err != nil {
		return nil, 503
	}
	if !allowed {
		return nil, 403
	}
	now := time.Now()
	event, err := feedbackEvent(ctx, db, user, id, now)
	if err != nil {
		return nil, 503
	}
	if event == nil {
		return nil, 404
	}
	cards, err := cardsByEvent(ctx, db, profile, []bson.M{event})
	if err != nil {
		return nil, 503
	}
	byID := map[string]bson.M{}
	targets := map[string]bool{}
	for _, card := range cards[id] {
		byID[text(card, "id")] = card
		targets[text(card, "targetUserId")] = true
	}
	stamp := cmp.Or(strings.TrimSpace(req.Feedback.SubmittedAt), util.ISO(now))
	changed := []string{}
	answers := []bson.M{}
	for _, card := range req.Feedback.Cards {
		key, target := strings.TrimSpace(card.ID), strings.TrimSpace(card.TargetID)
		if mingle(event) {
			valid := byID[key]
			if valid == nil || valid["kind"] != card.Kind || text(valid, "targetUserId") != target {
				return nil, 400
			}
		}
		if key == "" {
			continue
		}
		kind, comment := strings.TrimSpace(card.Kind), ""
		if kind == "event" {
			comment = strings.TrimSpace(card.Comment)
			if utf8.RuneCountInString(comment) > 160 {
				return nil, 400
			}
		}
		answers = append(answers, bson.M{"cardId": key, "kind": kind, "targetUserId": nullableID(target), "targetRole": strings.TrimSpace(card.Role), "primaryValue": strings.TrimSpace(card.Primary), "secondaryValue": strings.TrimSpace(card.Secondary), "eventComment": comment, "personalityTraitIds": util.TrimmedStrings(card.Traits), "tags": bson.A{}, "submittedAtIso": stamp, "updatedDate": stamp, "updatedUser": user})
		changed = append(changed, target)
	}
	if len(answers) == 0 {
		return nil, 400
	}
	state, fields, err := stateForWrite(ctx, db, user, id, stamp)
	if err != nil {
		return nil, 503
	}
	fields["removed"], fields["submittedAtIso"], fields["removedAtIso"] = false, stamp, nil
	prepareTransition(fields, state, event, user, true, false)
	if saveAnswers(ctx, db, user, id, stamp, answers) != nil || saveState(ctx, db, state, fields) != nil {
		return nil, 503
	}
	changed = util.DistinctIDs(changed)
	recipients := []string{}
	if feedbackBucket(state) != "feedbacked" {
		for _, uid := range changed {
			if uid != user && targets[uid] {
				recipients = append(recipients, uid)
			}
		}
	}
	if len(recipients) > 0 {
		title := cmp.Or(text(event, "title"), "Event")
		const icon = "/assets/logo/heart.webp"
		_, err = outbox.Enqueue(ctx, notify.NotificationIntent{Type: "feedback-submitted", EntityType: "event", EntityID: id, RecipientScope: "feedback-targets", RecipientUserIDs: recipients, Title: "New feedback", Body: "You received feedback for " + title + ".", ClickURL: "/game", IconURL: cmp.Or(text(event, "imageUrl"), icon), BadgeURL: icon, Tag: "feedback-submitted-" + id + "-" + user, Payload: map[string]string{"eventId": id, "eventTitle": title, "senderUserId": user}, CreatedUser: user})
		if err != nil {
			return nil, 503
		}
	}
	if len(changed) > 0 {
		rows, err := store.Find[bson.M](ctx, db.Collection("users"), bson.M{"userId": bson.M{"$in": changed}}, options.Find().SetProjection(bson.M{"userId": 1, "workspaceGroupId": 1, "profileStatus": 1}))
		if err != nil {
			return nil, 503
		}
		byUser := map[string]bson.M{}
		for _, row := range rows {
			byUser[text(row, "userId")] = row
		}
		for _, uid := range changed {
			u := byUser[uid]
			if u == nil {
				u = bson.M{"userId": uid}
			}
			if affinity.UserChanged(ctx, db, u) != nil {
				return nil, 503
			}
		}
	}
	result, err := Detail(ctx, db, profile, id)
	if err != nil {
		return nil, 503
	}
	return result, 200
}
