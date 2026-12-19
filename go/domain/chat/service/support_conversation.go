package service

import (
	"cmp"
	"context"
	"errors"
	"strings"
	"time"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"github.com/fssrepository/myscoutee-base/server/go/domain/access/security"
	admin "github.com/fssrepository/myscoutee-base/server/go/domain/administration/api"
	telemetry "github.com/fssrepository/myscoutee-base/server/go/domain/administration/service"
	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/api"
	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/document"
	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/mapper"
	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/repository"
	chats "github.com/fssrepository/myscoutee-base/server/go/domain/chat/service"
	accounts "github.com/fssrepository/myscoutee-server/go/domain/accounts/service"
	groups "github.com/fssrepository/myscoutee-server/go/domain/groups/service"
)

func UpdateSupportCase(ctx context.Context, c chats.Chats, id, subject, action string) (bson.M, int) {
	id = strings.TrimSpace(id)
	if id == "" {
		return nil, 400
	}
	snap, status := c.Require(ctx, id)
	if status == 404 {
		return nil, 403
	}
	if status != 200 {
		return nil, status
	}
	u := snap.Actor
	actor, base := mapper.Text(u, "userId"), mapper.Text(u, "workspaceGroupId")
	if !chats.IsAdmin(u) || !mapper.Support(snap.Viewer) || snap.Viewer.SupportBaseGroupID != base {
		return nil, 403
	}
	allowed, err := security.Allows(ctx, c.DB, "chat.support.manage", actor, cmp.Or(strings.TrimSpace(subject), actor), id, map[string]bool{"actorCanManageSupportChat": true})
	if err != nil {
		return nil, 503
	}
	if !allowed {
		return nil, 403
	}
	action = strings.ToLower(strings.TrimSpace(action))
	next := map[string]string{"pick": "picked", "unpick": "pending", "solve": "solved", "block": "blocked", "reopen": "pending"}[action]
	if next == "" {
		return nil, 400
	}
	state := document.SupportCaseRecord{Status: next, UpdatedAtISO: util.ISO(time.Now())}
	if next != "pending" {
		name := cmp.Or(mapper.Text(u, "name"), actor)
		state.Assignee = &document.SupportCaseAssigneeRecord{UserID: actor, Name: name, Initials: cmp.Or(mapper.Text(u, "initials"), mapper.MessageInitials(name))}
	}
	if err := c.EnsureOwners(ctx, &snap, ""); err != nil {
		return nil, 503
	}
	rows := c.DB.Collection(api.ChatCollection)
	for _, chat := range snap.Records {
		if chat.SupportBaseGroupID != base || !mapper.Support(&chat) {
			continue
		}
		fields := bson.M{"supportCase": state, "channelType": "appSupport", "ownerId": cmp.Or(strings.TrimSpace(chat.OwnerID), id)}
		if _, err := rows.UpdateOne(ctx, bson.M{"_id": chat.MongoID, "id": id}, bson.M{"$set": fields}); err != nil {
			return nil, 503
		}
	}
	if err := accounts.RefreshSupportCounters(ctx, c.DB); err != nil {
		return nil, 503
	}
	telemetry.Record(ctx, c.Redis, c.Demo, nil, admin.AdminTelemetryEvent{EventKey: "admin.support.case." + action, Domain: "support", EntityID: id, ActorUserID: actor})
	return c.ByID(ctx, id)
}

func SendAdminSupportMessage(ctx context.Context, c chats.Chats, target, req bson.M, supportStatus string) (bson.M, int) {
	targetID, actor, text := mapper.Text(target, "userId"), mapper.Text(req, "adminUserId"), mapper.Text(req, "text")
	if targetID == "" || actor == "" || text == "" {
		return nil, 400
	}
	var moderator bson.M
	if err := c.DB.Collection("users").FindOne(ctx, bson.M{"userId": actor}).Decode(&moderator); err != nil && !errors.Is(err, mongo.ErrNoDocuments) {
		return nil, 503
	}
	workspace := mapper.Text(target, "workspaceGroupId")
	var base, groupName string
	if workspace != "" {
		spaces, err := groups.NotificationWorkspaces(ctx, c.DB, []string{workspace})
		if err != nil {
			return nil, 503
		}
		base, groupName = spaces[workspace].BaseID, spaces[workspace].Name
	}
	app := chats.IsAdmin(moderator)
	adminGroup := mapper.Text(moderator, "workspaceGroupId")
	if app && adminGroup != base {
		return nil, 404
	}
	groupCase := workspace != "" && !app
	if groupCase && workspace != adminGroup {
		return nil, 403
	}
	id, title, channel := "c-support-admin-"+targetID, "MyScoutee Support", "appSupport"
	if groupCase {
		id, title, channel = "c-moderation-group-"+targetID, cmp.Or(groupName, workspace), "groupSupport"
	}
	key := mapper.Text(req, "id")
	stable := key != ""
	if stable {
		previous, err := repository.Message(ctx, c.DB, id, key)
		if err != nil {
			return nil, 503
		}
		if previous != nil {
			return c.MessageDTO(ctx, previous, actor, false)
		}
	} else {
		key = util.UUID()
	}
	name := cmp.Or(mapper.Text(req, "adminName"), mapper.Text(moderator, "name"), actor)
	initials := cmp.Or(mapper.Text(req, "adminInitials"), mapper.Text(moderator, "initials"), mapper.MessageInitials(name))
	targetName := cmp.Or(mapper.Text(target, "name"), targetID)
	now := time.Now()
	stamp := util.ISO(now)
	state := document.SupportCaseRecord{Status: supportStatus, UpdatedAtISO: stamp, Assignee: &document.SupportCaseAssigneeRecord{UserID: actor, Name: name, Initials: initials}}
	members := []string{targetID, actor}
	rows := c.DB.Collection(api.ChatCollection)
	records := []api.Chat{}
	for _, owner := range util.DistinctIDs(members) {
		avatar, label := initials, title
		if owner == actor {
			avatar = cmp.Or(mapper.Text(target, "initials"), mapper.MessageInitials(targetName))
			label += " · " + targetName
		}
		fields := bson.M{"memberIds": members, "channelType": channel, "avatar": avatar, "title": label, "ownerId": nil, "supportCase": nil}
		if !groupCase {
			fields["ownerId"], fields["supportCase"] = id, state
			fields["supportBaseGroupId"] = nil
			if adminGroup != "" {
				fields["supportBaseGroupId"] = adminGroup
			}
		}
		initial := bson.M{"_id": chats.OwnerKey(owner, id), "unread": 0, "lastMessage": "", "lastSenderId": "", "dateIso": stamp}
		var saved api.Chat
		err := rows.FindOneAndUpdate(ctx, bson.M{"ownerUserId": owner, "id": id}, bson.M{"$set": fields, "$setOnInsert": initial}, options.FindOneAndUpdate().SetUpsert(true).SetReturnDocument(options.After)).Decode(&saved)
		if err != nil {
			return nil, 503
		}
		records = append(records, saved)
	}
	if !groupCase && accounts.RefreshSupportCounters(ctx, c.DB) != nil {
		return nil, 503
	}
	mine := false
	m := &document.ChatMessage{ChatID: id, ID: key, Sender: name, SenderAvatar: &document.ChatAvatarRecord{ID: actor, Initials: initials, Gender: mapper.Gender(mapper.Text(moderator, "gender"))}, Text: text, Time: now.Format("3:04 PM"), SentAtISO: stamp, Mine: &mine, ReadBy: []document.ChatReadAvatarRecord{}, Reactions: []document.ChatMessageReactionRecord{}, Attachments: []document.ChatMessageAttachmentRecord{}}
	event := "chat.message.sent"
	if stable {
		event = ""
	}
	return c.InsertMessage(ctx, records, m, actor, stable, event, actor)
}
