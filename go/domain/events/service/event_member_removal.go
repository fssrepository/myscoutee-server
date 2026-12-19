package service

import (
	"context"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	notify "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/api"
	notifications "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	access "github.com/fssrepository/myscoutee-server/go/domain/access/security"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"slices"
	"time"
)

type RemovalRoom struct {
	Event    bson.M
	Accepted []string
	Removed  bool
}

type EventRemoval struct {
	EventMemberStatus
	Pending, Announce bool
	Repair, Applied   bool
	Successor         string
	Sources           []string
	Promoted          []string
	ChatUsers         []string
	Tournament        []RemovalRoom
	Assets            map[string]string
}

func removeTournamentParticipation(ctx context.Context, db *mongo.Database, id, target, actor, now string) ([]RemovalRoom, error) {
	rooms, err := tournamentRooms(ctx, db, id)
	if err != nil || len(rooms) == 0 {
		return nil, err
	}
	members := db.Collection("activityMembers")
	filter := bson.M{"ownerType": "event", "ownerId": bson.M{"$in": rooms}, "userId": target, "status": bson.M{"$nin": []string{"deleted", "suppressed", "removed"}}}
	var affected []string
	if err := members.Distinct(ctx, "ownerId", filter).Decode(&affected); err != nil || len(affected) == 0 {
		return nil, err
	}
	patch := DeletedMemberFields(actor, now)
	patch["status"] = "removed"
	if _, err := members.UpdateMany(ctx, filter, bson.M{"$set": patch}); err != nil {
		return nil, err
	}
	result := []RemovalRoom{}
	for _, room := range rooms {
		snapshot, err := memberSnapshot(ctx, db, "event", room, true)
		if err != nil {
			return nil, err
		}
		if err := saveEventMembers(ctx, db, room, false, snapshot); err != nil {
			return nil, err
		}
		accepted, _ := snapshot["acceptedMemberUserIds"].([]string)
		if len(accepted) > 0 {
			event, err := memberEvent(ctx, db, room, true)
			if err != nil {
				return nil, err
			}
			if event != nil {
				result = append(result, RemovalRoom{event, accepted, slices.Contains(affected, room)})
			}
		}
	}
	return result, nil
}

func removalAudience(ctx context.Context, db *mongo.Database, id string, change *EventRemoval) error {
	snapshot, err := memberSnapshot(ctx, db, "event", id, false)
	if err != nil {
		return err
	}
	change.Accepted, _ = snapshot["acceptedMemberUserIds"].([]string)
	// Organizers who do not occupy seats still participate in the event chat.
	rows, err := store.Find[bson.M](ctx, db.Collection("activityMembers"), bson.M{"ownerType": "event", "ownerId": id}, options.Find().SetProjection(bson.M{"userId": 1, "status": 1}))
	if err != nil {
		return err
	}
	for _, row := range rows {
		if memberStatus(row) == "accepted" {
			change.ChatUsers = append(change.ChatUsers, memberText(row, "userId"))
		}
	}
	change.ChatUsers = util.DistinctIDs(change.ChatUsers)
	return nil
}

func RemoveManagedEventMember(ctx context.Context, db *mongo.Database, user bson.M, id, target string, outbox notify.NotificationDelivery, queue func() error, cleanup func(string) (map[string]string, error)) (*EventRemoval, int) {
	actor := memberText(user, "userId")
	if id == "" || actor == "" || target == "" || target == actor {
		return nil, 400
	}
	lock := eventJoinLock(id)
	lock.Lock()
	defer lock.Unlock()
	event, err := memberEvent(ctx, db, id, true)
	if err != nil {
		return nil, 503
	}
	if event == nil || memberText(event, "workspaceGroupId") != memberText(user, "workspaceGroupId") {
		return nil, 403
	}
	members := db.Collection("activityMembers")
	filter := bson.M{"ownerType": "event", "ownerId": id, "userId": target}
	var current bson.M
	if err := members.FindOne(ctx, filter).Decode(&current); err != nil && err != mongo.ErrNoDocuments {
		return nil, 503
	}
	state := memberStatus(current)
	invited := state == "pending" && invitation(current)
	inviter := invited && actor == memberText(current, "invitedByUserId")
	ownerOverride := event["creatorUserId"] == actor && state == "accepted" && roleOf(current, event, nil) == "Admin"
	if !inviter && !ownerOverride {
		allowed, err := access.CanApplyEventMemberAction(ctx, db, "event.member.remove", event, actor, target, current)
		if err != nil {
			return nil, 503
		}
		if !allowed {
			return nil, 403
		}
	}
	if current == nil || state == "deleted" || invited && !inviter {
		return nil, 200
	}
	manage, err := access.CanManageMembers(ctx, db, "event", id, actor, memberText(user, "workspaceGroupId"))
	if err != nil {
		return nil, 503
	}
	if !manage && inviter {
		err = members.FindOne(ctx, bson.M{"ownerType": "event", "ownerId": id, "userId": actor, "status": "accepted", "role": "Manager"}).Err()
		if err != nil && err != mongo.ErrNoDocuments {
			return nil, 503
		}
		manage = err == nil
	}
	if (manage || ownerOverride) && queue() != nil {
		return nil, 503
	}
	now := util.ISO(time.Now())
	filter["_id"], filter["status"], filter["role"] = current["_id"], current["status"], current["role"]
	saved, err := members.UpdateOne(ctx, filter, bson.M{"$set": DeletedMemberFields(actor, now)})
	if err != nil {
		return nil, 503
	}
	if saved.MatchedCount == 0 {
		return nil, 409
	}
	change := &EventRemoval{Applied: true, EventMemberStatus: EventMemberStatus{Event: event, At: now, Action: "removed", Description: "removed from"}, Pending: state == "pending", Announce: state == "accepted"}
	if change.Announce {
		change.Name, err = memberDisplayName(ctx, db, target)
		if err != nil {
			return nil, 503
		}
		change.Tournament, err = removeTournamentParticipation(ctx, db, id, target, actor, now)
		if err != nil {
			return nil, 503
		}
	}
	if !change.Pending {
		change.Assets, err = cleanup(now)
		if err != nil {
			return nil, 503
		}
	}
	waiting, err := refreshWithWaitlist(ctx, db, event, true, outbox)
	if err != nil {
		return nil, 503
	}
	change.Promoted = waiting.promoted
	if change.Pending {
		if invited {
			inbox := notifications.Inbox{DB: db, Recipient: target}
			if inbox.MarkEventInvitationResolved(ctx, id) != nil {
				return nil, 503
			}
		}
		return change, 200
	}
	if reconcileParticipation(ctx, db, id, nil) != nil || removalAudience(ctx, db, id, change) != nil {
		return nil, 503
	}
	if change.Announce && NotifyEventMemberStatus(ctx, outbox, &change.EventMemberStatus, target, actor) != nil {
		return nil, 503
	}
	return change, 200
}
