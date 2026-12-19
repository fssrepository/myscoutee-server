package service

import (
	"context"
	"maps"
	"slices"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	notifications "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/api"
	"github.com/fssrepository/myscoutee-server/go/domain/accounts/repository"
	community "github.com/fssrepository/myscoutee-server/go/domain/community/service"
	events "github.com/fssrepository/myscoutee-server/go/domain/events/service"
	"github.com/fssrepository/myscoutee-server/go/domain/groups/api"
	"github.com/fssrepository/myscoutee-server/go/domain/groups/mapper"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

func admin(m bson.M) bool { return mapper.Bucket(m) == "hosting" }
func memberIDs(members []bson.M, selectMember func(bson.M) bool) []string {
	ids := []string{}
	for _, m := range members {
		if selectMember(m) {
			ids = append(ids, text(m, "userId"))
		}
	}
	return ids
}

func actionGroup(ctx context.Context, db *mongo.Database, id string) (bson.M, int) {
	var g bson.M
	err := db.Collection("communityGroups").FindOne(ctx, bson.M{"_id": id}).Decode(&g)
	if err == mongo.ErrNoDocuments {
		return nil, 404
	}
	if err != nil {
		return nil, 503
	}
	return g, 200
}

func claimGroup(ctx context.Context, db *mongo.Database, g bson.M, user, expected string) int {
	result, err := db.Collection("communityGroups").UpdateOne(ctx, bson.M{"_id": g["_id"], "lifecycleStatus": expected, "ownerReleasedAtIso": g["ownerReleasedAtIso"]}, bson.M{"$set": bson.M{"ownerUserId": user, "lifecycleStatus": "active", "updatedAtIso": util.ISO(time.Now())}, "$inc": bson.M{"version": int64(1)}})
	if err != nil {
		return 503
	}
	if result.MatchedCount == 0 {
		return 409
	}
	return 200
}

func applyAction(ctx context.Context, db *mongo.Database, g, own, target bson.M, actor, action string) int {
	id, uid := text(g, "_id"), text(target, "userId")
	self, owner := actor == uid, g["ownerUserId"] == uid
	restore := action == "restore" && self && target["status"] == "deleted" && target["role"] == "Admin" && mapper.Bucket(target) == "trash" && g["lifecycleStatus"] == "deleted"
	if g["lifecycleStatus"] == "deleted" && !restore || action != "restore" && !mapper.Visible(g, own) {
		return 404
	}
	awaiting := g["lifecycleStatus"] == "under-review"
	if awaiting && !slices.Contains([]string{"take-over", "remove", "restore"}, action) {
		return 409
	}
	switch action {
	case "restore":
		if !self || mapper.Bucket(target) != "trash" {
			return 403
		}
		target["role"], target["organizerOnly"], target["managerGrantedByUserId"] = "Member", false, nil
		if restore {
			if status := claimGroup(ctx, db, g, actor, "deleted"); status != 200 {
				return status
			}
			target["role"] = "Admin"
		}
		if target["status"] == "blocked" {
			target["status"], target["requestKind"], target["pendingSource"] = "pending", "join", "member"
		} else {
			target["status"] = "accepted"
		}
	case "accept":
		if target["status"] != "pending" || target["requestKind"] == "invite" && !self || target["requestKind"] != "invite" && (!admin(own) || self) {
			return 403
		}
		policy, _ := g["policy"].(bson.M)
		if policy["workspace"] == true {
			user, err := store.One[bson.M](db.Collection("users").FindOne(ctx, bson.M{"userId": uid}))
			if err != nil {
				return 503
			}
			if user == nil {
				return 404
			}
			if err := repository.Admit(ctx, db, g, *user); err != nil {
				return 503
			}
		}
		target["status"], target["requestKind"], target["pendingSource"] = "accepted", nil, nil
	case "remove":
		if target["status"] != "accepted" && target["status"] != "pending" || !self && (!admin(own) || owner || admin(target)) {
			return 403
		}
		target["status"], target["managerGrantedByUserId"] = "blocked", nil
		if self {
			target["status"] = "deleted"
		}
	case "grant-vote", "revoke-vote":
		if !admin(own) || target["status"] != "accepted" {
			return 403
		}
		target["votingEligible"] = action == "grant-vote"
	case "promote-admin":
		if !admin(own) || self || target["status"] != "accepted" || admin(target) {
			return 403
		}
		target["role"], target["managerGrantedByUserId"] = "Admin", actor
	case "step-down-admin", "revoke-admin":
		if !admin(target) || action == "step-down-admin" && !self || action == "revoke-admin" && (!admin(own) || self || owner || target["managerGrantedByUserId"] != actor) {
			return 403
		}
		target["role"], target["organizerOnly"], target["managerGrantedByUserId"] = "Member", false, nil
	case "take-over":
		if !self || !awaiting || target["status"] != "accepted" {
			return 403
		}
		if !admin(target) {
			rows, err := activeMembers(ctx, db, id)
			if err != nil {
				return 503
			}
			if slices.ContainsFunc(rows, admin) {
				return 403
			}
		}
		if status := claimGroup(ctx, db, g, actor, "under-review"); status != 200 {
			return status
		}
		target["role"], target["managerGrantedByUserId"] = "Admin", nil
	case "set-organizer-only", "set-participant":
		if !self || !admin(target) {
			return 403
		}
		target["organizerOnly"] = action == "set-organizer-only"
	default:
		return 400
	}
	target["organizerOnly"] = target["organizerOnly"] == true
	target["votingEligible"] = target["votingEligible"] == true
	now := util.ISO(time.Now())
	target["updatedDate"], target["actionAtIso"], target["communityActor"], target["communityAction"] = now, now, actor, action
	return 200
}

func updateGroupAfterAction(ctx context.Context, db *mongo.Database, g, previous, target bson.M, actor, action string, remaining []bson.M) error {
	id, now := text(g, "_id"), text(target, "actionAtIso")
	groups := db.Collection("communityGroups")
	delta := 0
	if previous["status"] == "pending" {
		delta--
	}
	if target["status"] == "pending" {
		delta++
	}
	if delta != 0 {
		if err := changePending(ctx, db, id, delta); err != nil {
			return err
		}
	} else if _, err := groups.UpdateOne(ctx, bson.M{"_id": id}, bson.M{"$max": bson.M{"updatedAtIso": now}, "$inc": bson.M{"version": int64(1)}}); err != nil {
		return err
	}
	state := "deleted"
	candidates := []string{}
	if len(remaining) > 0 {
		released := g["ownerUserId"] == target["userId"] && (action == "remove" || action == "step-down-admin")
		if g["lifecycleStatus"] == "under-review" || !released && slices.ContainsFunc(remaining, admin) {
			return nil
		}
		state = "under-review"
		candidates = memberIDs(remaining, func(m bson.M) bool { return m["userId"] != actor && admin(m) })
		if len(candidates) == 0 {
			candidates = memberIDs(remaining, func(m bson.M) bool { return m["userId"] != actor && m["status"] == "accepted" })
		}
	}
	_, err := groups.UpdateOne(ctx, bson.M{"_id": id, "lifecycleStatus": bson.M{"$ne": "deleted"}}, bson.M{"$set": bson.M{"lifecycleStatus": state, "ownerReleasedAtIso": now, "updatedAtIso": now, "takeoverCandidates": candidates}, "$inc": bson.M{"version": int64(1)}})
	return err
}

func memberTransition(ctx context.Context, outbox notifications.NotificationDelivery, g, target bson.M, actor, action string, remaining []bson.M) error {
	uid := text(target, "userId")
	released := g["ownerUserId"] == uid && g["ownerReleasedAtIso"] == target["actionAtIso"]
	if released && g["lifecycleStatus"] == "under-review" || action == "take-over" {
		kind := "owner-left"
		if action == "take-over" {
			kind = "takeover"
		}
		if err := notifyMembers(ctx, outbox, g, kind, actor, target, accounts.ProfileStrings(g["takeoverCandidates"]), true); err != nil {
			return err
		}
	}
	switch action {
	case "restore", "accept":
		if target["status"] == "pending" {
			return notifyMembers(ctx, outbox, g, "join-requested", actor, target, memberIDs(remaining, admin), false)
		}
		ids := memberIDs(remaining, func(m bson.M) bool {
			return m["status"] == "accepted" && (g["hideMembers"] != true || admin(m) || m["userId"] == uid)
		})
		return notifyMembers(ctx, outbox, g, "member-joined", actor, target, ids, true)
	case "remove":
		if !released {
			return notifyMembers(ctx, outbox, g, "member-removed", actor, target, append([]string{uid}, memberIDs(remaining, admin)...), true)
		}
	case "promote-admin", "revoke-admin", "step-down-admin":
		return notifyMembers(ctx, outbox, g, "role-changed", actor, target, []string{uid}, true)
	}
	return nil
}

func actionResult(ctx context.Context, db *mongo.Database, actor, g, target bson.M, remaining []bson.M) (bson.M, int) {
	id, uid := text(g, "_id"), text(actor, "userId")
	rows := []bson.M{}
	if g["lifecycleStatus"] != "deleted" && !(target["userId"] == uid && target["status"] == "deleted") {
		var status int
		rows, status = Roster(ctx, db, actor, id, false)
		if status != 200 {
			return nil, status
		}
	}
	var owner, current bson.M
	users := db.Collection("users")
	err := users.FindOne(ctx, bson.M{"userId": g["ownerUserId"]}, options.FindOne().SetProjection(bson.M{"name": 1, "images": 1, "locationCoordinates": 1})).Decode(&owner)
	if err == mongo.ErrNoDocuments && !slices.Contains(api.BaseIDs, id) {
		return nil, 404
	}
	if err != nil && err != mongo.ErrNoDocuments {
		return nil, 503
	}
	if err = users.FindOne(ctx, bson.M{"userId": uid}, options.FindOne().SetProjection(bson.M{"menuCounters": 1})).Decode(&current); err != nil {
		return nil, 503
	}
	own, err := findMember(ctx, db, id, uid)
	if err != nil {
		return nil, 503
	}
	spaces, err := profiles(ctx, db, uid, []string{id})
	if err != nil {
		return nil, 503
	}
	count := mapper.Members{}
	for _, m := range remaining {
		if m["status"] == "accepted" {
			count.Accepted++
			count.HasAdmin = count.HasAdmin || admin(m)
		}
	}
	group := mapper.Group(g, owner, actor, own, spaces[id], count, counters(current, true))
	return bson.M{"members": rows, "counterOverrides": nil, "group": group}, 200
}

func MemberAction(ctx context.Context, db *mongo.Database, actor bson.M, id, user, action string, outbox notifications.NotificationDelivery) (bson.M, int) {
	uid := text(actor, "userId")
	g, status := actionGroup(ctx, db, id)
	if status != 200 {
		return nil, status
	}
	previous, err := findMember(ctx, db, id, user)
	if err != nil {
		return nil, 503
	}
	if previous == nil {
		return nil, 404
	}
	own, err := findMember(ctx, db, id, uid)
	if err != nil {
		return nil, 503
	}
	replay := previous["communityAction"] == action && previous["communityActor"] == uid && (admin(own) || uid == user && action != "grant-vote" && action != "revoke-vote")
	target := maps.Clone(previous)
	if !replay {
		if status = applyAction(ctx, db, g, own, target, uid, action); status != 200 {
			return nil, status
		}
		if status = events.TransitionCommunityMember(ctx, db, target, previous); status != 200 {
			return nil, status
		}
	}
	remaining, err := activeMembers(ctx, db, id)
	if err != nil {
		return nil, 503
	}
	if !replay {
		if err = updateGroupAfterAction(ctx, db, g, previous, target, uid, action, remaining); err != nil {
			return nil, 503
		}
	}
	g, status = actionGroup(ctx, db, id)
	if status != 200 {
		return nil, status
	}
	if g["groupType"] == "community" {
		if err = community.GroupAdminsChanged(ctx, db, id); err != nil {
			return nil, 503
		}
	}
	if !replay && (target["status"] == "deleted" || target["status"] == "blocked") {
		if _, err = db.Collection("users").UpdateOne(ctx, bson.M{"userId": user, "activeWorkspaceGroupId": id}, bson.M{"$unset": bson.M{"activeWorkspaceGroupId": ""}}); err != nil {
			return nil, 503
		}
	}
	if err = memberTransition(ctx, outbox, g, target, uid, action, remaining); err != nil {
		return nil, 503
	}
	return actionResult(ctx, db, actor, g, target, remaining)
}
