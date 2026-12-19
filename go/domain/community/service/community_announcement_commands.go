package service

import (
	"context"
	"fmt"
	"slices"
	"strings"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	notify "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/api"
	media "github.com/fssrepository/myscoutee-server/go/domain/media/api"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

type SaveAnnouncementRequest struct {
	ID                 *string
	CommunityID, Title string
	Body               *string
	Voting             bool
	DeadlineISO        string
	Attachments        []media.DocumentAttachment
	Version            *int64
}
type AnnouncementCommand struct{ Action, Choice string }

func updateAnnouncement(ctx context.Context, db *mongo.Database, row, conditions, update bson.M, roster audience) (bson.M, int) {
	if conditions == nil {
		conditions = bson.M{}
	}
	conditions["_id"], conditions["version"] = store.MongoID(documentID(row)), row["version"]
	update["$inc"] = bson.M{"version": int64(1)}
	changed := db.Collection(announcements).FindOneAndUpdate(ctx, conditions, update, options.FindOneAndUpdate().SetReturnDocument(options.After))
	if changed.Err() == mongo.ErrNoDocuments {
		return nil, 409
	}
	var result bson.M
	if changed.Decode(&result) != nil {
		return nil, 503
	}
	raw, err := changed.Raw()
	if err != nil || syncContributionRecord(ctx, db, announcements, result, raw, &roster) != nil {
		return nil, 503
	}
	return result, 200
}
func SaveAnnouncement(ctx context.Context, db *mongo.Database, actor, profile string, r SaveAnnouncementRequest, outbox notify.NotificationDelivery) (bson.M, int) {
	roster, status := announcementAudience(ctx, db, actor, r.CommunityID, true)
	if status != 200 {
		return nil, status
	}
	title := strings.TrimSpace(r.Title)
	if title == "" || util.Length(title) > 160 || r.Body == nil || util.Length(*r.Body) > 12000 || len(r.Attachments) > 10 {
		return nil, 400
	}
	var old bson.M
	if r.ID != nil {
		old, _, status = visibleAnnouncement(ctx, db, actor, *r.ID)
		if status != 200 {
			return nil, status
		}
		if old["communityId"] != r.CommunityID || old["status"] == "trash" {
			return nil, 400
		}
		if !sameVersion(old, r.Version) || !r.Voting && len(caseDocuments(old, "ballots")) > 0 {
			return nil, 409
		}
	}
	now := time.Now().UTC().Format(taskDate)
	var deadline any
	reopened := false
	if r.Voting {
		end := util.ParseExactInstant(r.DeadlineISO)
		if end == nil {
			return nil, 400
		}
		date := end.Format(taskDate)
		deadline = date
		reopened = old["status"] == "published" && date > now && date != old["deadlineIso"]
	}
	var existing struct {
		Attachments []media.DocumentAttachment `bson:"attachments"`
	}
	if old != nil {
		raw, err := bson.Marshal(old)
		if err != nil || bson.Unmarshal(raw, &existing) != nil {
			return nil, 503
		}
	}
	if r.Attachments == nil {
		r.Attachments = []media.DocumentAttachment{}
	}
	for _, f := range r.Attachments {
		if !f.Valid([]string{actor, profile}, existing.Attachments) {
			return nil, 400
		}
	}
	fields := bson.M{"title": title, "body": strings.TrimSpace(*r.Body), "attachments": r.Attachments, "voting": r.Voting, "deadlineIso": deadline, "updatedAtIso": now}
	var row bson.M
	if old == nil {
		fields["_id"] = util.UUID()
		fields["authorAccountId"] = actor
		fields["communityId"] = r.CommunityID
		fields["status"] = "draft"
		fields["ballots"] = bson.A{}
		fields["createdAtIso"] = now
		fields["version"] = int64(0)
		raw, err := bson.Marshal(fields)
		if err != nil {
			return nil, 503
		}
		if _, err = db.Collection(announcements).InsertOne(ctx, bson.Raw(raw)); err != nil {
			return nil, 503
		}
		if syncContributionRecord(ctx, db, announcements, fields, raw, &roster) != nil {
			return nil, 503
		}
		row = fields
	} else {
		if reopened {
			fields["closedAtIso"], fields["closureNotifiedAtIso"] = nil, nil
		}
		removed := []string{}
		for _, prev := range existing.Attachments {
			if !slices.ContainsFunc(r.Attachments, func(f media.DocumentAttachment) bool { return prev.URL == f.URL }) {
				removed = append(removed, prev.URL)
			}
		}
		update := bson.M{"$set": fields}
		if len(removed) > 0 {
			fields["documentCleanupPending"] = true
			update["$addToSet"] = bson.M{"pendingDocumentDeletes": bson.M{"$each": removed}}
		}
		row, status = updateAnnouncement(ctx, db, old, nil, update, roster)
		if status != 200 {
			return nil, status
		}
	}
	if row["status"] == "published" {
		action := "updated"
		if reopened {
			action = "reopened"
		}
		if notifyAnnouncement(ctx, db, outbox, roster, row, actor, action, fmt.Sprint(row["version"]), false) != nil {
			return nil, 503
		}
	}
	return announcementItem(ctx, db, actor, row, roster)
}
func AnnouncementAction(ctx context.Context, db *mongo.Database, actor, id string, cmd AnnouncementCommand, outbox notify.NotificationDelivery) (bson.M, int) {
	old, roster, status := visibleAnnouncement(ctx, db, actor, id)
	if status != 200 {
		return nil, status
	}
	now := time.Now().UTC().Format(taskDate)
	var row bson.M
	if cmd.Action == "vote" {
		if old["status"] != "published" || old["voting"] != true || old["closedAtIso"] != nil || !slices.Contains(ballotChoices, cmd.Choice) {
			return nil, 409
		}
		for _, b := range caseDocuments(old, "ballots") {
			if b["voterAccountId"] == actor {
				return nil, 409
			}
		}
		if !slices.ContainsFunc(roster.accepted, func(m bson.M) bool { return m["userId"] == actor && m["votingEligible"] == true }) {
			return nil, 403
		}
		filter := bson.M{"status": "published", "voting": true, "closedAtIso": nil, "deadlineIso": bson.M{"$gt": now}, "ballots.voterAccountId": bson.M{"$ne": actor}}
		ballot := bson.M{"voterAccountId": actor, "choice": cmd.Choice, "castAtIso": now}
		row, status = updateAnnouncement(ctx, db, old, filter, bson.M{"$push": bson.M{"ballots": ballot}, "$set": bson.M{"updatedAtIso": now}}, roster)
		if status != 200 {
			return nil, status
		}
		if notifyAnnouncement(ctx, db, outbox, roster, row, actor, "voted", actor, true) != nil {
			return nil, 503
		}
	} else {
		if !slices.Contains(roster.admins, actor) {
			return nil, 403
		}
		if cmd.Action == "close" {
			if old["voting"] != true || old["status"] != "published" {
				return nil, 400
			}
			row, status = closeAnnouncement(ctx, db, outbox, roster, old, actor, now)
			if status != 200 {
				return nil, status
			}
		} else {
			next := map[string]string{"publish": "published", "unpublish": "draft", "restore": "draft", "trash": "trash"}[cmd.Action]
			if next == "" {
				return nil, 400
			}
			fields := bson.M{"status": next, "updatedAtIso": now}
			if next == "published" && old["publishedAtIso"] == nil {
				fields["publishedAtIso"] = now
			}
			row, status = updateAnnouncement(ctx, db, old, nil, bson.M{"$set": fields}, roster)
			if status != 200 {
				return nil, status
			}
			if next == "published" || old["status"] == "published" {
				if notifyAnnouncement(ctx, db, outbox, roster, row, actor, cmd.Action, fmt.Sprint(row["version"]), false) != nil {
					return nil, 503
				}
			}
		}
	}
	return announcementItem(ctx, db, actor, row, roster)
}
func closeAnnouncement(ctx context.Context, db *mongo.Database, outbox notify.NotificationDelivery, roster audience, row bson.M, actor, now string) (bson.M, int) {
	if row["closedAtIso"] == nil {
		var status int
		row, status = updateAnnouncement(ctx, db, row, bson.M{"status": "published", "closedAtIso": nil}, bson.M{"$set": bson.M{"closedAtIso": now, "updatedAtIso": now}}, roster)
		if status != 200 {
			return nil, status
		}
	}
	if row["closureNotifiedAtIso"] == nil {
		if notifyAnnouncement(ctx, db, outbox, roster, row, actor, "closed", text(row, "closedAtIso"), false) != nil {
			return nil, 503
		}
		filter := bson.M{"_id": store.MongoID(documentID(row)), "closedAtIso": row["closedAtIso"], "closureNotifiedAtIso": nil}
		if _, err := db.Collection(announcements).UpdateOne(ctx, filter, bson.M{"$set": bson.M{"closureNotifiedAtIso": time.Now().UTC().Format(taskDate)}}); err != nil {
			return nil, 503
		}
	}
	return row, 200
}
func notifyAnnouncement(ctx context.Context, db *mongo.Database, outbox notify.NotificationDelivery, roster audience, row bson.M, actor, action, occurrence string, admins bool) error {
	ids := []string{}
	for _, m := range roster.accepted {
		if m["userId"] != actor && (!admins || m["role"] == "Admin") {
			ids = append(ids, text(m, "userId"))
		}
	}
	if len(ids) == 0 {
		return nil
	}
	profiles, err := store.Find[bson.M](ctx, db.Collection("users"), bson.M{"workspaceGroupId": roster.id, "accountUserId": bson.M{"$in": ids}}, options.Find().SetProjection(bson.M{"userId": 1}))
	if err != nil || len(profiles) == 0 {
		return err
	}
	recipients := make([]string, 0, len(profiles))
	for _, p := range profiles {
		recipients = append(recipients, text(p, "userId"))
	}
	id, title, kind := documentID(row), text(row, "title"), "announcement-"+action
	payload := map[string]string{"workspaceGroupId": roster.id, "announcementId": id, "notification_message_key": "notification.kind." + kind + ".message"}
	_, err = outbox.EnqueueOnce(ctx, kind+":"+id+":"+occurrence, notify.NotificationIntent{
		Type: kind, EntityType: "announcement", EntityID: id, RecipientScope: "community-members", RecipientUserIDs: recipients, Title: title, Body: title, ClickURL: "/game?announcementId=" + id, BadgeURL: "/assets/logo/heart.webp", Tag: "announcement:" + id, Payload: payload, CreatedUser: actor})
	return err
}
