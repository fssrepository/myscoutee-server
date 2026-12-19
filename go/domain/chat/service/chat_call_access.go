package service

import (
	"context"
	"strings"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"

	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/api"
	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/mapper"
	"github.com/fssrepository/myscoutee-server/go/domain/access/security"
)

func CanModerate(ctx context.Context, db *mongo.Database, chat *api.Chat, u bson.M) (bool, error) {
	owner := memberOwner(chat)
	if owner == "" {
		return false, nil
	}
	parts := strings.FieldsFunc(chat.OwnerID, func(r rune) bool { return r == ':' })
	event := strings.TrimSpace(chat.EventID)
	if event == "" {
		if owner == "event" {
			event = strings.TrimSpace(chat.OwnerID)
		} else if len(parts) > 1 || (len(parts) > 0 && owner == "group") {
			event = strings.TrimSpace(parts[0])
		}
	}
	actor, workspace := mapper.Text(u, "userId"), mapper.Text(u, "workspaceGroupId")
	if ok, err := security.CanManageMembers(ctx, db, "event", event, actor, workspace); err != nil || ok {
		return ok, err
	}
	if owner != "group" {
		return false, nil
	}
	group := strings.TrimSpace(chat.GroupID)
	if group == "" && len(parts) > 2 {
		group = strings.Join(parts[2:], ":")
	}
	return security.CanManageMembers(ctx, db, "group", group, actor, workspace)
}
