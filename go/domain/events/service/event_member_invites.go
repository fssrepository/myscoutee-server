package service

import (
	"cmp"
	"context"
	"hash/maphash"
	"slices"
	"sync"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	access "github.com/fssrepository/myscoutee-server/go/domain/access/security"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

// Bound the lock table while serializing admission checks for the same event.
var eventJoinLocks [256]sync.Mutex
var eventJoinSeed = maphash.MakeSeed()

func eventJoinLock(id string) *sync.Mutex {
	return &eventJoinLocks[maphash.String(eventJoinSeed, id)%uint64(len(eventJoinLocks))]
}

type InviteResult struct {
	Event      bson.M
	Invited    []string
	Rejections []bson.M
}

func occupiesCapacity(m bson.M) bool {
	state := memberStatus(m)
	return m["organizerOnly"] != true && (state == "accepted" || state == "I" || state == "pending" && invitation(m))
}

func InviteEventMembers(ctx context.Context, db *mongo.Database, user bson.M, id string, ids []string) (InviteResult, int) {
	result := InviteResult{Invited: []string{}, Rejections: []bson.M{}}
	if id == "" {
		return result, 400
	}
	ok, err := access.EventMemberAllowed(ctx, db, "event.member.invite", id, user)
	if err != nil {
		return result, 503
	}
	if !ok {
		return result, 403
	}
	return persistEventInvites(ctx, db, memberText(user, "userId"), id, ids, nil)
}

func ClaimEventMember(ctx context.Context, db *mongo.Database, invite, event bson.M, uid string) (bool, int) {
	owner, id := memberText(invite, "ownerUserId"), memberText(invite, "eventId")
	if invite["claimedUserId"] != uid || event["sourceId"] != id || invite["reusable"] != true && event["ownerUserId"] != owner {
		return false, 403
	}
	result, status := persistEventInvites(ctx, db, owner, id, []string{uid}, event)
	if status != 200 {
		return false, status
	}
	for _, reject := range result.Rejections {
		if reject["reason"] != "already-member" {
			return false, 409
		}
	}
	return len(result.Invited) > 0, 200
}

func persistEventInvites(ctx context.Context, db *mongo.Database, actor, id string, ids []string, record bson.M) (InviteResult, int) {
	result := InviteResult{Invited: []string{}, Rejections: []bson.M{}, Event: record}
	lock := eventJoinLock(id)
	lock.Lock()
	defer lock.Unlock()
	if record == nil {
		selected, err := memberResource(ctx, db, "event", id)
		if err != nil {
			return result, 503
		}
		if selected != nil {
			err = db.Collection("events").FindOne(ctx, bson.M{"_id": store.MongoID(memberID(selected))}, options.FindOne().SetProjection(bson.M{"sourceId": 1, "title": 1, "imageUrl": 1, "location": 1, "updatedDate": 1, "createdDate": 1, "startAtIso": 1, "pricing": 1, "creatorUserId": 1, "admins": 1, "capacityTotal": 1})).Decode(&result.Event)
			if err != nil {
				return result, 503
			}
		}
	}
	event := result.Event
	members := db.Collection("activityMembers")
	existing, err := store.Find[bson.M](ctx, members, bson.M{"ownerType": "event", "ownerId": id})
	if err != nil {
		return result, 503
	}
	organizer := memberText(event, "creatorUserId") == actor || slices.Contains(accounts.ProfileStrings(event["admins"]), actor)
	byUser := map[string]bson.M{}
	occupied := map[string]bool{}
	for _, m := range existing {
		uid := memberText(m, "userId")
		if uid == "" {
			continue
		}
		byUser[uid] = m
		if occupiesCapacity(m) {
			occupied[uid] = true
		}
		if uid == actor && memberStatus(m) == "accepted" && slices.Contains([]string{"Admin", "Manager"}, memberText(m, "role")) {
			organizer = true
		}
	}
	total := accounts.Count(event["capacityTotal"])
	now := util.ISO(time.Now())
	writes := []mongo.WriteModel{}
	var managers map[string]bool
	for _, uid := range util.DistinctIDs(ids) {
		current := byUser[uid]
		reason := ""
		if current != nil && memberStatus(current) != "deleted" {
			reason = "already-member"
		} else if total > 0 && len(occupied) >= total && !occupied[uid] {
			reason = "capacity-full"
		}
		if reason != "" {
			result.Rejections = append(result.Rejections, bson.M{"userId": uid, "reason": reason})
			continue
		}
		if managers == nil {
			managers, err = loadEventManagers(ctx, db, id)
			if err != nil {
				return result, 503
			}
		}
		next := bson.M{"ownerType": "event", "ownerId": id, "userId": uid, "status": "pending", "pendingSource": "admin", "requestKind": "invite", "invitedByUserId": actor, "actionAtIso": now, "updatedDate": now, "updatedUser": actor, "organizerOnly": current["organizerOnly"] == true, "votingEligible": false}
		next["role"] = memberText(current, "role")
		if next["role"] != "Manager" && next["role"] != "Admin" {
			next["role"] = roleOf(bson.M{"ownerType": "event", "userId": uid}, event, managers)
		}
		next["syncKey"] = memberText(current, "syncKey")
		if next["syncKey"] == "" {
			next["syncKey"] = util.UUID()
		}
		next["metAtIso"] = cmp.Or(memberText(current, "metAtIso"), now)
		next["metWhere"] = cmp.Or(memberText(current, "metWhere"), memberText(event, "location"))
		next["createdDate"] = cmp.Or(memberText(current, "createdDate"), now)
		next["createdUser"] = actor
		if current != nil {
			next["createdUser"] = memberText(current, "createdUser")
		}
		issueVIP(next, current, organizer, event["pricing"], now)
		if current == nil {
			next["_id"] = bson.NewObjectID()
			writes = append(writes, mongo.NewInsertOneModel().SetDocument(next))
		} else {
			filter := bson.M{"_id": store.MongoID(memberID(current)), "status": current["status"]}
			writes = append(writes, mongo.NewUpdateOneModel().SetFilter(filter).SetUpdate(bson.M{"$set": next}))
		}
		if occupiesCapacity(next) {
			occupied[uid] = true
		}
		result.Invited = append(result.Invited, uid)
	}
	if len(writes) == 0 {
		return result, 200
	}
	saved, err := members.BulkWrite(ctx, writes)
	if mongo.IsDuplicateKeyError(err) {
		return result, 409
	}
	if err != nil {
		return result, 503
	}
	if saved.InsertedCount+saved.MatchedCount != int64(len(writes)) {
		return result, 409
	}
	if event != nil {
		if err = refreshEventMembers(ctx, db, id, false); err != nil {
			return result, 503
		}
	}
	return result, 200
}
