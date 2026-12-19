package service

import (
	"cmp"
	"context"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	notify "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/api"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"slices"
	"time"
)

type waitlistChange struct {
	promoted []string
	changed  int
}

// Caller holds eventJoinLock. Invitations reserve seats until resolved.
func refreshWithWaitlist(ctx context.Context, db *mongo.Database, event bson.M, single bool, outbox notify.NotificationDelivery) (waitlistChange, error) {
	var result waitlistChange
	id := memberText(event, "sourceId")
	patch, err := memberSnapshot(ctx, db, "event", id, true)
	if err != nil {
		return result, err
	}
	actor := cmp.Or(memberText(event, "creatorUserId"), "system")
	if accounts.Count(patch["pendingMembers"]) > 0 && accounts.Count(patch["capacityTotal"]) > 0 && memberText(event, "cancelledAtIso") == "" {
		result, err = adjustWaitlist(ctx, db, id, actor, patch, single)
		if err != nil {
			return result, err
		}
	}
	if result.changed > 0 {
		err = refreshEventMembers(ctx, db, id, true)
	} else {
		err = saveEventMembers(ctx, db, id, true, patch)
	}
	if err == nil && len(result.promoted) > 0 {
		err = NotifyInvitees(ctx, outbox, event, result.promoted, actor)
	}
	return result, err
}

func adjustWaitlist(ctx context.Context, db *mongo.Database, id, actor string, patch bson.M, single bool) (waitlistChange, error) {
	var result waitlistChange
	accepted, _ := patch["acceptedMemberUserIds"].([]string)
	invited, _ := patch["invitedMemberUserIds"].([]string)
	reserved := 0
	for _, uid := range invited {
		if !slices.Contains(accepted, uid) {
			reserved++
		}
	}
	free := accounts.Count(patch["capacityTotal"]) - len(accepted) - reserved
	if free == 0 {
		return result, nil
	}
	kind, source, next, limit := "waitlist", "admin", "waitlist-invite", free
	var inviter any = actor
	if free < 0 {
		kind, source, next, limit = "waitlist-invite", "member", "waitlist", -free
		inviter = nil
	} else if single {
		limit = 1
	}
	collection := db.Collection("activityMembers")
	filter := bson.M{"ownerType": "event", "ownerId": id, "status": "pending", "requestKind": kind}
	rows, err := store.Find[bson.M](ctx, collection, filter, options.Find().SetProjection(bson.M{"userId": 1, "actionAtIso": 1, "createdDate": 1, "syncKey": 1}))
	if err != nil {
		return result, err
	}
	slices.SortFunc(rows, func(a, b bson.M) int {
		for _, k := range []string{"actionAtIso", "createdDate"} {
			if n := cmp.Compare(util.SortableDate(memberText(a, k)), util.SortableDate(memberText(b, k))); n != 0 {
				return n
			}
		}
		if n := cmp.Compare(memberText(a, "syncKey"), memberText(b, "syncKey")); n != 0 {
			return n
		}
		return cmp.Compare(memberID(a), memberID(b))
	})
	if free < 0 {
		slices.Reverse(rows)
	}
	set := bson.M{"requestKind": next, "pendingSource": source, "invitedByUserId": inviter, "updatedUser": actor, "updatedDate": util.ISO(time.Now())}
	for _, row := range rows {
		if result.changed == limit {
			break
		}
		uid := memberText(row, "userId")
		if uid == "" {
			continue
		}
		filter["_id"] = row["_id"]
		filter["userId"] = uid
		updated, err := collection.UpdateOne(ctx, filter, bson.M{"$set": set})
		if err != nil {
			return result, err
		}
		if updated.ModifiedCount == 0 {
			continue
		}
		result.changed++
		if free > 0 {
			result.promoted = append(result.promoted, uid)
		}
	}
	return result, nil
}

func (s EventScheduler) sweepWaitlist(ctx context.Context, outbox notify.NotificationDelivery, event bson.M, db *mongo.Database) (int, error) {
	id := memberText(event, "sourceId")
	lock := eventJoinLock(id)
	lock.Lock()
	defer lock.Unlock()
	snapshot, err := JoinSnapshot(ctx, db, id)
	if err != nil || accounts.Count(snapshot["capacityTotal"]) <= 0 {
		return 0, err
	}
	actor := cmp.Or(memberText(event, "creatorUserId"), "system")
	change, err := adjustWaitlist(ctx, db, id, actor, snapshot, false)
	if err != nil || change.changed == 0 {
		return 0, err
	}
	if err = s.MembersChanged(ctx, db, id, actor); err != nil {
		return 0, err
	}
	if err = refreshEventMembers(ctx, db, id, true); err != nil {
		return 0, err
	}
	if len(change.promoted) > 0 {
		if err = s.Refresh(ctx, db, change.promoted); err != nil {
			return 0, err
		}
		if err = NotifyInvitees(ctx, outbox, event, change.promoted, actor); err != nil {
			return 0, err
		}
	}
	return change.changed, nil
}
