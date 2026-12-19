package service

import (
	"context"
	"slices"
	"strings"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"

	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/document"
	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/repository"
	chats "github.com/fssrepository/myscoutee-base/server/go/domain/chat/service"
)

func ReportEvidence(ctx context.Context, db *mongo.Database, profile bson.M, target, chatID, messageID string) (*document.ChatMessage, error) {
	reporter, _ := profile["userId"].(string)
	if reporter == "" || target == "" || chatID == "" || messageID == "" {
		return nil, nil
	}
	chat, err := (chats.Directory{DB: db}).FindByOwnerUserIDAndChatID(ctx, reporter, chatID)
	if err != nil || chat == nil || !slices.Contains(util.DistinctIDs(chat.MemberIDs), target) {
		return nil, err
	}
	if ok, err := Allows(ctx, db, chat, profile); err != nil || !ok {
		return nil, err
	}
	m, err := repository.Message(ctx, db, chatID, messageID)
	if err != nil || m == nil || m.SenderAvatar == nil || strings.TrimSpace(m.SenderAvatar.ID) != target {
		return nil, err
	}
	return m, nil
}

// Admin review is bounded to the original reporter's chat and the verified sender.
func Reported(ctx context.Context, db *mongo.Database, reporter, target, chatID, messageID string) (any, []bson.M, error) {
	empty := []bson.M{}
	if reporter == "" || target == "" || chatID == "" || messageID == "" {
		return nil, empty, nil
	}
	chat, err := (chats.Directory{DB: db}).FindByOwnerUserIDAndChatID(ctx, reporter, chatID)
	if err != nil || chat == nil || !slices.Contains(util.DistinctIDs(chat.MemberIDs), target) {
		return nil, empty, err
	}
	m, err := repository.Message(ctx, db, chatID, messageID)
	if err != nil || m == nil || m.ID != messageID || m.SenderAvatar == nil || strings.TrimSpace(m.SenderAvatar.ID) != target {
		return nil, empty, err
	}
	page, err := repository.MessagePage(ctx, db, chatID, 0, 50)
	if err != nil {
		return nil, nil, err
	}
	messages := make([]bson.M, 0, len(page))
	for _, message := range slices.Backward(page) {
		row := bson.M{"id": message.ID, "sender": message.Sender, "senderUserId": nil, "senderInitials": nil, "senderGender": nil, "text": message.Text, "time": message.Time, "sentAtIso": message.SentAtISO}
		if avatar := message.SenderAvatar; avatar != nil {
			row["senderUserId"], row["senderInitials"], row["senderGender"] = avatar.ID, avatar.Initials, avatar.Gender
		}
		messages = append(messages, row)
	}
	return chat.Title, messages, nil
}
