package service

import (
	"context"
	"time"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	changes "github.com/fssrepository/myscoutee-base/server/go/common/config/mongo"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"github.com/fssrepository/myscoutee-server/go/domain/accounts/repository"
	"github.com/fssrepository/myscoutee-server/go/domain/groups/mapper"
)

func counterRevision(state bson.M) int64 {
	switch n := state["revision"].(type) {
	case int32:
		return int64(n)
	case int64:
		return n
	}
	return 0
}

func counterState(next, previous bson.M) bson.M {
	old, _ := previous["groupCounterState"].(bson.M)
	before, _ := old["bucket"].(string)
	bucket := mapper.Bucket(next)
	rev := counterRevision(old)
	state := bson.M{"revision": rev}
	if bucket != "" {
		state["bucket"] = bucket
	}
	if old != nil && bucket == before {
		return state
	}
	rev++
	state["revision"] = rev
	deltas := bson.M{"groups_hosting": 0, "groups_participation": 0, "groups_invitations": 0, "groups_pending": 0, "groups_trash": 0}
	if before != "" {
		deltas["groups_"+before] = -1
	}
	if bucket != "" {
		deltas["groups_"+bucket] = 1
	}
	id, _ := next["_id"].(string)
	state["pending"] = bson.M{"userId": next["userId"], "revision": rev, "sourceKey": "group-member-" + util.ReceiptID(id), "deltas": deltas}
	return state
}

func finishCounter(ctx context.Context, db *mongo.Database, m bson.M) error {
	state, _ := m["groupCounterState"].(bson.M)
	change, _ := state["pending"].(bson.M)
	if change == nil {
		return nil
	}
	source, _ := change["sourceKey"].(string)
	user, _ := m["userId"].(string)
	deltas, _ := change["deltas"].(bson.M)
	rev := counterRevision(state)
	if err := repository.ApplyMenuChange(ctx, db, user, nil, source, rev, deltas); err != nil {
		return err
	}
	_, err := db.Collection("activityMembers").UpdateOne(ctx, bson.M{"_id": m["_id"], "groupCounterState.revision": rev, "groupCounterState.pending.sourceKey": source}, bson.M{"$set": bson.M{"groupCounterState.pending": nil}})
	return err
}

func previousIdentity(m bson.M) bson.M {
	state, _ := m["groupCounterState"].(bson.M)
	return bson.M{"_id": m["_id"], "ownerType": "community", "status": m["status"], "role": m["role"], "actionAtIso": m["actionAtIso"], "groupCounterState.revision": state["revision"]}
}

func RegisterCommunityMember(ctx context.Context, db *mongo.Database, next, previous bson.M) int {
	if err := finishCounter(ctx, db, previous); err != nil {
		return 503
	}
	next["groupCounterState"] = counterState(next, previous)
	members := db.Collection("activityMembers")
	if previous == nil {
		if _, err := members.InsertOne(ctx, next); err != nil {
			if mongo.IsDuplicateKeyError(err) {
				return 409
			}
			return 503
		}
	} else {
		result, err := members.ReplaceOne(ctx, previousIdentity(previous), next)
		if err != nil {
			return 503
		}
		if result.MatchedCount == 0 {
			return 409
		}
	}
	if err := finishCounter(ctx, db, next); err != nil {
		return 503
	}
	return 200
}

func WatchMembershipCounters(stream *changes.Changes, db *mongo.Database) {
	stream.Watch(changes.Subscription{Name: "CommunityMembershipCounters", Collections: []string{"activityMembers"}, Fields: []string{"groupCounterState"}, Run: func(ctx context.Context) (time.Time, error) { return RecoverMembershipCounters(ctx, db) }})
}

func RecoverMembershipCounters(ctx context.Context, db *mongo.Database) (time.Time, error) {
	c := db.Collection("activityMembers")
	filter := bson.M{"ownerType": "community", "$or": bson.A{bson.M{"groupCounterState": nil}, bson.M{"groupCounterState.pending": bson.M{"$ne": nil}}}}
	rows, err := store.Find[bson.M](ctx, c, filter, options.Find().SetLimit(50))
	if err != nil {
		return time.Time{}, err
	}
	for _, row := range rows {
		if row["groupCounterState"] == nil {
			state := counterState(row, nil)
			result, err := c.UpdateOne(ctx, previousIdentity(row), bson.M{"$set": bson.M{"groupCounterState": state}})
			if err != nil {
				return time.Time{}, err
			}
			if result.MatchedCount == 0 {
				continue
			}
			row["groupCounterState"] = state
		}
		if err := finishCounter(ctx, db, row); err != nil {
			return time.Time{}, err
		}
	}
	if len(rows) == 50 {
		return time.Now().Add(10 * time.Second), nil
	}
	return time.Time{}, nil
}

// Preserve activity and notification fields updated independently of membership.
func TransitionCommunityMember(ctx context.Context, db *mongo.Database, next, previous bson.M) int {
	if err := finishCounter(ctx, db, previous); err != nil {
		return 503
	}
	next["groupCounterState"] = counterState(next, previous)
	filter := previousIdentity(previous)
	filter["groupCounterState.pending"] = nil
	fields := bson.M{}
	for _, key := range []string{"status", "role", "requestKind", "pendingSource", "organizerOnly", "actionAtIso", "updatedDate", "communityAction", "communityActor", "managerGrantedByUserId", "votingEligible", "groupCounterState"} {
		fields[key] = next[key]
	}
	result, err := db.Collection("activityMembers").UpdateOne(ctx, filter, bson.M{"$set": fields})
	if err != nil {
		return 503
	}
	if result.MatchedCount == 0 {
		return 409
	}
	if err = finishCounter(ctx, db, next); err != nil {
		return 503
	}
	return 200
}
