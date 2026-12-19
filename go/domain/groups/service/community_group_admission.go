package service

import (
	"context"
	"net/url"
	"slices"
	"strings"
	"time"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	notifications "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/api"
	"github.com/fssrepository/myscoutee-server/go/domain/accounts/repository"
	events "github.com/fssrepository/myscoutee-server/go/domain/events/service"
	"github.com/fssrepository/myscoutee-server/go/domain/groups/api"
	"github.com/fssrepository/myscoutee-server/go/domain/groups/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/groups/mapper"
)

func newMember(group bson.M, user, role, status, request, inviter string) bson.M {
	now := util.ISO(time.Now())
	id := text(group, "_id")
	member := bson.M{"_id": "community:" + id + ":" + user, "ownerType": "community", "ownerId": id, "userId": user, "role": role, "status": status, "metWhere": group["name"], "metAtIso": now, "actionAtIso": now, "updatedDate": now, "createdDate": now, "organizerOnly": false, "votingEligible": false}
	if request != "" {
		member["requestKind"] = request
		member["pendingSource"] = "member"
		if request == "invite" {
			member["pendingSource"] = "admin"
		}
	}
	if inviter != "" {
		member["invitedByUserId"] = inviter
	}
	return member
}

func findMember(ctx context.Context, db *mongo.Database, id, user string) (bson.M, error) {
	var member bson.M
	err := db.Collection("activityMembers").FindOne(ctx, bson.M{"ownerType": "community", "ownerId": id, "userId": user}).Decode(&member)
	if err == mongo.ErrNoDocuments {
		return nil, nil
	}
	return member, err
}

func Workspaces(ctx context.Context, db *mongo.Database, profile bson.M) ([]bson.M, int) {
	account, status := Actor(ctx, db, profile)
	if status != 200 {
		return nil, status
	}
	uid := text(account, "userId")
	own, err := memberships(ctx, db, uid, "")
	if err != nil {
		return nil, 503
	}
	ids := []string{}
	for gid, m := range own {
		if m["status"] == "accepted" || m["status"] == "pending" {
			ids = append(ids, gid)
		}
	}
	if strings.EqualFold(text(account, "hostTier"), "Admin") {
		ids = append(ids, api.BaseIDs...)
	}
	groups, err := store.Find[bson.M](ctx, db.Collection("communityGroups"), bson.M{"_id": bson.M{"$in": ids}, "lifecycleStatus": bson.M{"$ne": "deleted"}}, options.Find().SetSort(bson.D{{Key: "name", Value: 1}, {Key: "_id", Value: 1}}))
	if err != nil {
		return nil, 503
	}
	for _, g := range groups {
		id := text(g, "_id")
		if own[id] != nil || !slices.Contains(api.BaseIDs, id) {
			continue
		}
		// Only an absent base membership can be created automatically.
		previous, err := findMember(ctx, db, id, uid)
		if err != nil {
			return nil, 503
		}
		if previous != nil {
			continue
		}
		m := newMember(g, uid, "Admin", "accepted", "", "")
		if status := events.RegisterCommunityMember(ctx, db, m, nil); status != 200 {
			if status != 409 {
				return nil, status
			}
			m, err = findMember(ctx, db, id, uid)
			if err != nil {
				return nil, 503
			}
		} else if err := repository.Admit(ctx, db, g, account); err != nil {
			return nil, 503
		}
		own[id] = m
	}
	spaces, err := profiles(ctx, db, uid, ids)
	if err != nil {
		return nil, 503
	}
	result := []bson.M{}
	for _, g := range groups {
		id := text(g, "_id")
		m := own[id]
		if m["status"] == "accepted" || m["status"] == "pending" {
			result = append(result, mapper.Workspace(g, m, spaces[id]))
		}
	}
	return result, 200
}

func changePending(ctx context.Context, db *mongo.Database, id string, delta int) error {
	_, err := db.Collection("communityGroups").UpdateOne(ctx, bson.M{"_id": id}, bson.M{"$inc": bson.M{"pendingMembers": delta, "version": int64(1)}, "$set": bson.M{"updatedAtIso": util.ISO(time.Now())}})
	return err
}

func notifyMembers(ctx context.Context, outbox notifications.NotificationDelivery, g bson.M, action, actor string, member bson.M, recipients []string, attention bool) error {
	recipients = slices.DeleteFunc(util.DistinctIDs(recipients), func(id string) bool { return id == actor })
	if len(recipients) == 0 {
		return nil
	}
	id, name, kind := text(g, "_id"), text(g, "name"), "community-"+action
	payload := map[string]string{"workspaceGroupId": id, "workspaceGroupName": name, "communityGroupId": id, "senderUserId": actor, "memberUserId": text(member, "userId"), "notification_message_key": "notification.kind." + kind + ".message"}
	if attention {
		payload["communityAttention"] = "members"
	}
	_, err := outbox.EnqueueOnce(ctx, kind+":"+text(member, "_id")+":"+text(member, "actionAtIso"), notifications.NotificationIntent{
		Type: kind, EntityType: "community", EntityID: id, RecipientScope: "members", RecipientUserIDs: recipients, Title: name, Body: name, ClickURL: "/game?communityGroupId=" + url.QueryEscape(id), IconURL: text(g, "imageUrl"), BadgeURL: "/assets/logo/heart.webp", Tag: kind + ":" + id, Payload: payload, CreatedUser: actor,
	})
	return err
}

func VisibleGroup(ctx context.Context, db *mongo.Database, id, uid string) (bson.M, bson.M, int) {
	group, err := store.One[bson.M](db.Collection("communityGroups").FindOne(ctx, bson.M{"_id": id}))
	if err != nil {
		return nil, nil, 503
	}
	if group == nil {
		return nil, nil, 404
	}
	g := *group
	m, err := findMember(ctx, db, id, uid)
	if err != nil {
		return nil, nil, 503
	}
	if !mapper.Visible(g, m) {
		return nil, nil, 404
	}
	return g, m, 200
}

func Join(ctx context.Context, db *mongo.Database, profile bson.M, id string, outbox notifications.NotificationDelivery) (bson.M, int) {
	actor, status := Actor(ctx, db, profile)
	if status != 200 {
		return nil, status
	}
	uid := text(actor, "userId")
	g, m, status := VisibleGroup(ctx, db, id, uid)
	if status != 200 {
		return nil, status
	}
	if g["lifecycleStatus"] == "under-review" || g["moderationStatus"] != nil && g["moderationStatus"] != "accepted" {
		return nil, 403
	}
	if slices.Contains(api.BaseIDs, id) {
		if m["status"] == "blocked" {
			return nil, 403
		}
		if m["status"] != "accepted" {
			next := newMember(g, uid, "Member", "accepted", "", "")
			if code := events.RegisterCommunityMember(ctx, db, next, m); code != 200 {
				return nil, code
			}
			if m["status"] == "pending" && changePending(ctx, db, id, -1) != nil {
				return nil, 503
			}
			if repository.Admit(ctx, db, g, actor) != nil {
				return nil, 503
			}
		}
	} else {
		if m["status"] != "accepted" && m["status"] != "pending" {
			if g["visibility"] == "invitation" {
				return nil, 403
			}
			next := newMember(g, uid, "Member", "pending", "join", "")
			if code := events.RegisterCommunityMember(ctx, db, next, m); code != 200 {
				return nil, code
			}
			if changePending(ctx, db, id, 1) != nil {
				return nil, 503
			}
			m = next
		}
		if m["status"] == "pending" && m["requestKind"] == "join" {
			admins, err := store.Find[bson.M](ctx, db.Collection("activityMembers"), bson.M{"ownerType": "community", "ownerId": id, "status": "accepted", "role": "Admin"}, options.Find().SetProjection(bson.M{"userId": 1}))
			if err != nil {
				return nil, 503
			}
			recipients := []string{}
			for _, admin := range admins {
				recipients = append(recipients, text(admin, "userId"))
			}
			if err = notifyMembers(ctx, outbox, g, "join-requested", uid, m, recipients, false); err != nil {
				return nil, 503
			}
		}
	}
	return Read(ctx, db, bson.M{"accountUserId": uid}, dto.Query{}, id, false)
}
