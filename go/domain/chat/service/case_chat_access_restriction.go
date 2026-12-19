package service

import (
	"cmp"
	"context"
	"strings"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"

	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/api"
	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/mapper"
	community "github.com/fssrepository/myscoutee-server/go/domain/community/service"
	groups "github.com/fssrepository/myscoutee-server/go/domain/groups/api"
)

func Allows(ctx context.Context, db *mongo.Database, chat *api.Chat, actor bson.M) (bool, error) {
	if chat.ChannelType != "case" {
		return true, nil
	}
	if mapper.Text(actor, "workspaceGroupId") != groups.BaseIDs[1] {
		return false, nil
	}
	account := cmp.Or(mapper.Text(actor, "accountUserId"), mapper.Text(actor, "userId"))
	return community.Participant(ctx, db, chat.OwnerID, account, strings.TrimSpace(chat.CaseOfferID))
}
