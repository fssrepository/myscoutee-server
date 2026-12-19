package service

import (
	"context"
	"fmt"
	"maps"
	"net/url"
	"slices"
	"strings"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	notify "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/api"
	groups "github.com/fssrepository/myscoutee-server/go/domain/groups/api"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

type SaveCaseRequest struct {
	ID                           *string
	CommunityID, Title, CaseType string
	Description                  *string
	AudienceAll                  bool
	AudienceAccountIDs           []string
	Version                      *int64
}

func validFields(title string, description *string, kind string) bool {
	title = strings.TrimSpace(title)
	return title != "" && util.Length(title) <= 120 && description != nil && util.Length(*description) <= 120 && slices.Contains(caseTypes, kind)
}
func sameVersion(row bson.M, version *int64) bool {
	if version == nil {
		return row["version"] == nil
	}
	switch n := row["version"].(type) {
	case int32:
		return int64(n) == *version
	case int64:
		return n == *version
	}
	return false
}

type CaseChange struct {
	Record        bson.M
	Conversation  CaseConversation
	Action        string
	OccurrenceKey string
}

func SaveCase(ctx context.Context, db *mongo.Database, actor string, q SaveCaseRequest) (*CaseChange, int) {
	if !validFields(q.Title, q.Description, q.CaseType) {
		return nil, 400
	}
	var old bson.M
	group := strings.TrimSpace(q.CommunityID)
	if q.ID != nil {
		var status int
		old, status = visibleCase(ctx, db, actor, *q.ID)
		if status != 200 {
			return nil, status
		}
		if old["ownerAccountId"] != actor || old["status"] == "trash" {
			return nil, 403
		}
		if !sameVersion(old, q.Version) {
			return nil, 409
		}
		group = text(old, "communityId")
	}
	if group == "" && old["scheduledTaskId"] == nil {
		return nil, 400
	}
	roster, err := loadAudience(ctx, db, group)
	if err != nil {
		return nil, 503
	}
	if group != "" && (slices.Contains(groups.BaseIDs, group) || !roster.member(actor)) {
		return nil, 404
	}
	if old == nil && !slices.Contains(roster.admins, actor) && (q.AudienceAll || slices.ContainsFunc(q.AudienceAccountIDs, func(id string) bool { return id != actor })) {
		return nil, 403
	}
	audienceIDs := bson.A{actor}
	if group != "" {
		var ok bool
		audienceIDs, ok = roster.selectAudience(q.AudienceAll, q.AudienceAccountIDs)
		if !ok {
			return nil, 400
		}
	}
	now := util.ISO(time.Now().UTC())
	action := "updated"
	row := maps.Clone(old)
	if old == nil {
		action = "created"
		row = bson.M{"_id": util.UUID(), "baseGroupId": groups.BaseIDs[1], "communityId": group, "ownerAccountId": actor, "status": "open", "createdAtIso": now, "support": bson.A{}, "offers": bson.A{}, "recommendations": bson.A{}, "boardTasks": bson.A{}, "chatAccountIds": bson.A{}}
	}
	row["title"], row["description"], row["caseType"] = strings.TrimSpace(q.Title), strings.TrimSpace(*q.Description), q.CaseType
	row["audienceAll"], row["audienceAccountIds"], row["updatedAtIso"] = q.AudienceAll, audienceIDs, now
	states, _ := row["memberStates"].(bson.M)
	states = maps.Clone(states)
	if states == nil {
		states = bson.M{}
	}
	prior := caseConversation(old)
	participants, attention := bson.A{}, bson.A{}
	seen := map[string]bool{}
	for _, ids := range [][]string{accounts.ProfileStrings(audienceIDs), roster.admins, {actor}, prior.Participants} {
		for _, id := range ids {
			if seen[id] || states[id] == "removed" {
				continue
			}
			seen[id] = true
			participants = append(participants, id)
			status, _ := prior.membership(id)
			if status == "" {
				states[id] = "invited"
				if id == actor {
					states[id] = "accepted"
				}
			}
			if id != actor && (status == "" || status == "accepted" || status == "invited") {
				attention = append(attention, id)
			}
		}
	}
	row["memberStates"], row["participantAccountIds"], row["attentionAccountIds"] = states, participants, attention
	return persistCase(ctx, db, row, old, roster, action)
}

func persistCase(ctx context.Context, db *mongo.Database, row, old bson.M, roster audience, action string) (*CaseChange, int) {
	raw, status := saveCommunityRecord(ctx, db, cases, row, old, roster)
	if status != 200 {
		return nil, status
	}
	change := &CaseChange{Record: row, Action: action}
	if err := bson.Unmarshal(raw, &change.Conversation); err != nil {
		return nil, 503
	}
	return change, 200
}

func (change *CaseChange) Notify(ctx context.Context, db *mongo.Database, actor string, outbox notify.NotificationDelivery) error {
	c := change.Conversation
	ids := []string{}
	for _, id := range c.Participants {
		if status, _ := c.membership(id); id != actor && (status == "invited" || status == "accepted") {
			ids = append(ids, id)
		}
	}
	if len(ids) == 0 {
		return nil
	}
	group := groups.BaseIDs[1]
	profiles, err := store.Find[bson.M](ctx, db.Collection("users"), bson.M{"workspaceGroupId": group, "accountUserId": bson.M{"$in": ids}}, options.Find().SetProjection(bson.M{"userId": 1}))
	if err != nil || len(profiles) == 0 {
		return err
	}
	recipients := make([]string, 0, len(profiles))
	for _, p := range profiles {
		recipients = append(recipients, text(p, "userId"))
	}
	kind := "case-" + change.Action
	payload := map[string]string{"workspaceGroupId": group, "caseId": c.ID, "senderUserId": actor, "notification_message_key": "notification.kind." + kind + ".message"}
	key := kind + ":" + c.ID
	if change.OccurrenceKey != "" {
		key = kind + ":" + change.OccurrenceKey
	} else if change.Action != "reminder" {
		key = fmt.Sprintf("%s:%v", key, change.Record["version"])
	}
	_, err = outbox.EnqueueOnce(ctx, key, notify.NotificationIntent{
		Type: kind, EntityType: "case", EntityID: c.ID, RecipientScope: "participants", RecipientUserIDs: recipients, Title: c.Title, Body: c.Title,
		ClickURL: "/game?caseId=" + url.QueryEscape(c.ID), BadgeURL: "/assets/logo/heart.webp", Tag: "case:" + c.ID, Payload: payload, CreatedUser: actor})
	return err
}
func (change *CaseChange) Item(ctx context.Context, db *mongo.Database, actor string) (bson.M, int) {
	return caseDetailItem(ctx, db, actor, change.Record)
}
