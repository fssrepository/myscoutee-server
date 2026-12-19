package service

import (
	"context"
	"slices"
	"strings"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/api"
	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/document"
	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/mapper"
	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/repository"
	chats "github.com/fssrepository/myscoutee-base/server/go/domain/chat/service"
)

// The share picker needs all active selections from this sender, including older shares.
func SharedMessages(ctx context.Context, c chats.Chats, id, kind string) ([]bson.M, int) {
	snapshot, status := c.Require(ctx, id)
	if status != 200 {
		return nil, status
	}
	if kind != "event" && kind != "asset" {
		return nil, 400
	}
	viewer := mapper.Text(snapshot.Actor, "userId")
	messages, err := repository.ActiveShares(ctx, c.DB, snapshot.Viewer.ChatID, viewer, kind)
	if err != nil {
		return nil, 503
	}
	profiles, err := c.Profiles(ctx, mapper.ProfileIDs(messages))
	if err != nil {
		return nil, 503
	}
	result := make([]bson.M, len(messages))
	for i := range messages {
		result[i] = mapper.Message(&messages[i], viewer, profiles, c.SystemText)
	}
	return result, 200
}

func AddContactChatMembers(ctx context.Context, c chats.Chats, id string, requested []string) (bson.M, int) {
	snapshot, status := c.Require(ctx, id)
	if status != 200 {
		return nil, status
	}
	chat := snapshot.Viewer
	actor := mapper.Text(snapshot.Actor, "userId")
	if chat.ChannelType != "contact" || mapper.Text(snapshot.Actor, "accountUserId") != "" && mapper.Text(snapshot.Actor, "accountUserId") != actor {
		return nil, 403
	}
	for _, raw := range requested {
		if strings.TrimSpace(raw) == "" {
			return nil, 400
		}
	}
	targets := util.DistinctIDs(requested)
	if len(targets) > 100 {
		return nil, 400
	}
	if len(targets) == 0 {
		return c.ByID(ctx, chat.ChatID)
	}
	members := util.DistinctIDs(chat.MemberIDs)
	var additions, consents []string
	for _, target := range targets {
		if !slices.Contains(members, target) {
			additions = append(additions, target)
			consents = append(consents, chats.PairID(actor, target))
		}
	}
	collection := c.DB.Collection(api.ChatCollection)
	filter := bson.M{"id": chat.ChatID}
	if len(additions) > 0 {
		if _, status := c.ContactProfiles(ctx, actor, additions, false); status != 200 {
			return nil, status
		}
		count, err := c.DB.Collection(document.ContactChatAccessCollection).CountDocuments(ctx, bson.M{"_id": bson.M{"$in": consents}, "status": "approved"})
		if err != nil {
			return nil, 503
		}
		if count != int64(len(consents)) {
			return nil, 403
		}
		if _, err := collection.UpdateMany(ctx, filter, bson.M{"$addToSet": bson.M{"memberIds": bson.M{"$each": additions}}, "$inc": bson.M{"revision": int64(1)}}); err != nil {
			return nil, 503
		}
	}
	copies, err := c.FindByChatID(ctx, chat.ChatID)
	if err != nil || len(copies) == 0 {
		return nil, 503
	}
	participants := chatParticipants(copies)
	// Retrying an interrupted invitation creates missing copies without rewriting counters.
	for _, owner := range targets {
		fields := bson.M{"id": chat.ChatID, "ownerUserId": owner, "channelType": "contact", "memberIds": participants, "title": chat.Title, "avatar": chat.Avatar,
			"lastMessage": chat.LastMessage, "lastSenderId": chat.LastSenderID, "unread": 0, "revision": mapper.Revision(chat) + 1, "dateIso": chat.DateISO}
		if _, err := collection.UpdateOne(ctx, bson.M{"_id": chats.OwnerKey(owner, chat.ChatID)}, bson.M{"$setOnInsert": fields}, options.UpdateOne().SetUpsert(true)); err != nil {
			return nil, 503
		}
	}
	copies, err = c.FindByChatID(ctx, chat.ChatID)
	if err != nil {
		return nil, 503
	}
	participants = util.DistinctIDs(append(participants, chatParticipants(copies)...))
	if _, err := collection.UpdateMany(ctx, filter, bson.M{"$addToSet": bson.M{"memberIds": bson.M{"$each": participants}}}); err != nil {
		return nil, 503
	}
	return c.ByID(ctx, chat.ChatID)
}

func chatParticipants(copies []api.Chat) []string {
	var ids []string
	for _, copy := range copies {
		ids = append(ids, copy.MemberIDs...)
	}
	return util.DistinctIDs(ids)
}
