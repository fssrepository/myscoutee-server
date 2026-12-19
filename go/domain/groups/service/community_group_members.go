package service

import (
	"context"
	"slices"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	notifications "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/api"
	events "github.com/fssrepository/myscoutee-server/go/domain/events/service"
	"github.com/fssrepository/myscoutee-server/go/domain/groups/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/groups/mapper"
)

func activeMembers(ctx context.Context, db *mongo.Database, id string) ([]bson.M, error) {
	return store.Find[bson.M](ctx, db.Collection("activityMembers"), bson.M{"ownerType": "community", "ownerId": id, "status": bson.M{"$in": bson.A{"pending", "accepted"}}})
}

func Roster(ctx context.Context, db *mongo.Database, actor bson.M, id string, pendingOnly bool) ([]bson.M, int) {
	uid := text(actor, "userId")
	g, own, status := VisibleGroup(ctx, db, id, uid)
	if status != 200 {
		return nil, status
	}
	members, err := activeMembers(ctx, db, id)
	if err != nil {
		return nil, 503
	}
	admin := mapper.Bucket(own) == "hosting"
	ids := []string{}
	visible := []bson.M{}
	for _, m := range members {
		user := text(m, "userId")
		if pendingOnly && m["status"] != "pending" {
			continue
		}
		if !admin && uid != user && (m["status"] != "accepted" || g["hideMembers"] == true && m["role"] != "Admin") {
			continue
		}
		ids = append(ids, user)
		visible = append(visible, m)
	}
	result := []bson.M{}
	if len(ids) == 0 {
		return result, 200
	}
	rows, err := store.Find[bson.M](ctx, db.Collection("users"), bson.M{"userId": bson.M{"$in": ids}}, options.Find().SetProjection(bson.M{"userId": 1, "name": 1, "initials": 1, "gender": 1, "city": 1, "images": bson.M{"$slice": 1}}))
	if err != nil {
		return nil, 503
	}
	users := map[string]bson.M{}
	for _, row := range rows {
		users[text(row, "userId")] = row
	}
	for _, m := range visible {
		if user := users[text(m, "userId")]; user != nil {
			result = append(result, mapper.Member(m, user, uid))
		}
	}
	return result, 200
}

func MemberSummary(ctx context.Context, db *mongo.Database, actor bson.M, id string) (bson.M, int) {
	detail, status := Read(ctx, db, actor, dto.Query{}, id, false)
	if status != 200 {
		return nil, status
	}
	rows, status := Roster(ctx, db, actor, id, false)
	if status != 200 {
		return nil, status
	}
	accepted, pending := []string{}, []string{}
	for _, m := range rows {
		if m["status"] == "accepted" {
			accepted = append(accepted, text(m, "userId"))
		} else {
			pending = append(pending, text(m, "userId"))
		}
	}
	return bson.M{"ownerType": "community", "ownerId": id, "acceptedMembers": detail["acceptedMembers"], "pendingMembers": detail["pendingMembers"], "capacityTotal": detail["acceptedMembers"], "acceptedMemberUserIds": accepted, "pendingMemberUserIds": pending}, 200
}

func Invite(ctx context.Context, db *mongo.Database, actor bson.M, id string, ids []string, outbox notifications.NotificationDelivery) (bson.M, int) {
	uid := text(actor, "userId")
	g, own, status := VisibleGroup(ctx, db, id, uid)
	if status != 200 {
		return nil, status
	}
	if mapper.Bucket(own) != "hosting" || g["lifecycleStatus"] == "under-review" {
		return nil, 403
	}
	if ids == nil || len(ids) > 200 {
		return nil, 400
	}
	people, err := store.Find[bson.M](ctx, db.Collection("users"), bson.M{"userId": bson.M{"$in": ids}, "workspaceGroupId": nil}, options.Find().SetProjection(bson.M{"userId": 1}))
	if err != nil {
		return nil, 503
	}
	candidates := map[string]bool{}
	for _, u := range people {
		candidates[text(u, "userId")] = true
	}
	previous, err := store.Find[bson.M](ctx, db.Collection("activityMembers"), bson.M{"ownerType": "community", "ownerId": id, "userId": bson.M{"$in": ids}})
	if err != nil {
		return nil, 503
	}
	byUser := map[string]bson.M{}
	for _, m := range previous {
		user := text(m, "userId")
		byUser[user] = m
		if m["status"] == "accepted" || m["status"] == "pending" {
			delete(candidates, user)
		}
	}
	invited := []string{}
	for _, user := range ids {
		if !candidates[user] {
			continue
		}
		delete(candidates, user)
		member := newMember(g, user, "Member", "pending", "invite", uid)
		if status := events.RegisterCommunityMember(ctx, db, member, byUser[user]); status != 200 {
			return nil, status
		}
		invited = append(invited, user)
	}
	if len(invited) > 0 && changePending(ctx, db, id, len(invited)) != nil {
		return nil, 503
	}
	members, err := activeMembers(ctx, db, id)
	if err != nil {
		return nil, 503
	}
	for _, member := range members {
		user := text(member, "userId")
		if mapper.Bucket(member) == "invitations" && member["invitedByUserId"] == uid && slices.Contains(ids, user) {
			if notifyMembers(ctx, outbox, g, "invite", uid, member, []string{user}, false) != nil {
				return nil, 503
			}
		}
	}
	rows, status := Roster(ctx, db, actor, id, false)
	if status != 200 {
		return nil, status
	}
	detail, status := Read(ctx, db, actor, dto.Query{}, id, false)
	if status != 200 {
		return nil, status
	}
	return bson.M{"members": rows, "invitedUserIds": invited, "rejections": bson.A{}, "group": detail}, 200
}

func RequireAdmin(ctx context.Context, db *mongo.Database, actor bson.M, id string) int {
	g, status := actionGroup(ctx, db, id)
	if status != 200 {
		return status
	}
	own, err := findMember(ctx, db, id, text(actor, "userId"))
	if err != nil {
		return 503
	}
	if g["lifecycleStatus"] == "deleted" || g["lifecycleStatus"] == "under-review" || !admin(own) {
		return 403
	}
	return 200
}
