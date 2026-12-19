package service

import (
	"context"
	notifications "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/api"
	"github.com/fssrepository/myscoutee-server/go/domain/accounts/repository"
	events "github.com/fssrepository/myscoutee-server/go/domain/events/service"
	"github.com/fssrepository/myscoutee-server/go/domain/groups/api"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
)

func activateAndJoinBase(ctx context.Context, db *mongo.Database, account bson.M, id string, outbox notifications.NotificationDelivery) (bson.M, int) {
	uid := text(account, "userId")
	_, _, profile, code := repository.Workspace(ctx, db, uid, id)
	if code != 0 {
		return nil, code
	}
	if repository.Activate(ctx, db, uid, id) != nil {
		return nil, 503
	}
	g, member, code := VisibleGroup(ctx, db, id, uid)
	if code != 200 {
		return nil, code
	}
	if member["status"] != "accepted" {
		return nil, 403
	}
	if base := api.BaseID(text(g, "groupType")); base != "" && base != id {
		if _, code = Join(ctx, db, account, base, outbox); code != 200 {
			return nil, code
		}
	}
	return profile, 200
}

func ClaimIntegrationInvite(ctx context.Context, db *mongo.Database, invite, owner, recipient bson.M, outbox notifications.NotificationDelivery) int {
	uid, id := text(recipient, "userId"), text(invite, "eventId")
	if invite["ownerType"] != "community" || uid != invite["claimedUserId"] || recipient["workspaceGroupId"] != nil {
		return 403
	}
	if _, code := Invite(ctx, db, owner, id, []string{uid}, outbox); code != 200 {
		return code
	}
	member, err := findMember(ctx, db, id, uid)
	if err != nil {
		return 503
	}
	if member == nil {
		return 409
	}
	if member["status"] != "accepted" {
		actor := owner
		if member["requestKind"] == "invite" {
			actor = recipient
		}
		if _, code := MemberAction(ctx, db, actor, id, uid, "accept", outbox); code != 200 {
			return code
		}
	}
	_, code := activateAndJoinBase(ctx, db, recipient, id, outbox)
	return code
}

func ClaimEventInvite(ctx context.Context, db *mongo.Database, id string, inviter, recipient bson.M, outbox notifications.NotificationDelivery) (bson.M, int) {
	g, code := actionGroup(ctx, db, id)
	if code != 200 {
		return nil, code
	}
	account, uid := text(inviter, "accountUserId"), text(recipient, "userId")
	policy, _ := g["policy"].(bson.M)
	if inviter["workspaceGroupId"] != id || account == "" || recipient["workspaceGroupId"] != nil || g["lifecycleStatus"] == "deleted" || g["lifecycleStatus"] == "under-review" || g["moderationStatus"] != nil && g["moderationStatus"] != "accepted" || policy["workspace"] != true {
		return nil, 403
	}
	host, err := findMember(ctx, db, id, account)
	if err != nil {
		return nil, 503
	}
	if host["status"] != "accepted" {
		return nil, 403
	}
	m, err := findMember(ctx, db, id, uid)
	if err != nil {
		return nil, 503
	}
	if m["status"] == "blocked" || m["status"] == "pending" && m["communityAction"] == "restore" {
		return nil, 403
	}
	if m["status"] != "accepted" {
		next := newMember(g, uid, "Member", "pending", "invite", account)
		if code = events.RegisterCommunityMember(ctx, db, next, m); code != 200 {
			return nil, code
		}
		if m["status"] != "pending" && changePending(ctx, db, id, 1) != nil {
			return nil, 503
		}
		if _, code = MemberAction(ctx, db, recipient, id, uid, "accept", outbox); code != 200 {
			return nil, code
		}
	}
	return activateAndJoinBase(ctx, db, recipient, id, outbox)
}
