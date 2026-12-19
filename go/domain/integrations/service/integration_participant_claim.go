package service

import (
	"context"
	"regexp"
	"slices"
	"strings"
	"time"

	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/mapper"
	notifications "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/api"
	access "github.com/fssrepository/myscoutee-server/go/domain/access/security"
	events "github.com/fssrepository/myscoutee-server/go/domain/events/service"
	groups "github.com/fssrepository/myscoutee-server/go/domain/groups/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

const externalIDs = "integrationExternalIds"

var participantToken = regexp.MustCompile("^[A-Za-z0-9_-]{43}$")

type ClaimResult struct {
	Response    bson.M
	ChangedUser string
	InvitedBy   string
}

func bindParticipant(ctx context.Context, db *mongo.Database, invite bson.M, actor string) int {
	if bound := invite["claimedUserId"]; bound != nil && bound != actor {
		return 409
	}
	if invite["reusable"] == true {
		invite["claimedUserId"] = actor
		return 200
	}
	owner, participant := mapper.Text(invite, "ownerUserId"), mapper.Text(invite, "participantId")
	id := inviteDigest(owner + "\nparticipant\n" + participant)
	now := util.ISO(time.Now())
	mappings := db.Collection(externalIDs)
	filter := bson.M{"_id": id}
	update := bson.M{"$setOnInsert": bson.M{"ownerUserId": owner, "resourceType": "participant", "externalId": participant, "internalId": actor, "createdAtIso": now}}
	var mapping bson.M
	err := mappings.FindOneAndUpdate(ctx, filter, update, options.FindOneAndUpdate().SetUpsert(true).SetReturnDocument(options.After)).Decode(&mapping)
	if mongo.IsDuplicateKeyError(err) {
		err = mappings.FindOne(ctx, filter).Decode(&mapping)
	}
	if err == mongo.ErrNoDocuments {
		return 409
	}
	if err != nil {
		return 503
	}
	if mapping["internalId"] != actor {
		return 409
	}
	filter = bson.M{"_id": invite["_id"], "claimedUserId": bson.M{"$in": bson.A{nil, actor}}}
	result, err := db.Collection(participantInvites).UpdateOne(ctx, filter, bson.M{"$set": bson.M{"claimedUserId": actor, "claimedAtIso": now}})
	if err != nil {
		return 503
	}
	if result.MatchedCount != 1 {
		return 409
	}
	invite["claimedUserId"] = actor
	return 200
}

func claimRecord(ctx context.Context, db *mongo.Database, invite, owner bson.M) (bson.M, int) {
	id := mapper.Text(invite, "eventId")
	coll := db.Collection("events")
	var event bson.M
	if invite["reusable"] != true {
		err := coll.FindOne(ctx, ownedEvent(mapper.Text(invite, "ownerUserId"), id)).Decode(&event)
		if err == mongo.ErrNoDocuments {
			return nil, 404
		}
		if err != nil {
			return nil, 503
		}
		return event, 200
	}
	rows, err := coll.Find(ctx, bson.M{"sourceId": id, "workspaceGroupId": owner["workspaceGroupId"]})
	if err != nil {
		return nil, 503
	}
	defer rows.Close(ctx)
	for rows.Next(ctx) {
		var row bson.M
		if rows.Decode(&row) != nil {
			return nil, 503
		}
		if events.StoredStatus(row) == "T" {
			continue
		}
		uid := mapper.Text(row, "ownerUserId")
		if uid != "" && (row["creatorUserId"] == uid || slices.Contains(accounts.ProfileStrings(row["admins"]), uid)) {
			return row, 200
		}
		if event == nil {
			event = row
		}
	}
	if rows.Err() != nil {
		return nil, 503
	}
	if event == nil {
		return nil, 404
	}
	return event, 200
}

func ended(ctx context.Context, db *mongo.Database, event bson.M) (bool, error) {
	if event["expired"] == true {
		return true, nil
	}
	if end := mapper.Text(event, "endAtIso"); strings.TrimSpace(end) != "" {
		t, err := time.Parse(time.RFC3339Nano, end)
		if err != nil {
			return false, err
		}
		if !t.After(time.Now()) {
			return true, nil
		}
	}
	if event["mode"] != "Mingle" {
		return false, nil
	}
	err := db.Collection("activityMingleSessions").FindOne(ctx, bson.M{"eventId": event["sourceId"], "status": "COMPLETED"}, options.FindOne().SetProjection(bson.M{"_id": 1})).Err()
	if err == mongo.ErrNoDocuments {
		return false, nil
	}
	return err == nil, err
}

func ClaimParticipant(ctx context.Context, db *mongo.Database, user bson.M, token string, outbox notifications.NotificationDelivery) (ClaimResult, int) {
	var result ClaimResult
	if mapper.Text(user, "userId") == "" {
		return result, 401
	}
	if !participantToken.MatchString(token) {
		return result, 404
	}
	var invite, owner bson.M
	err := db.Collection(participantInvites).FindOne(ctx, bson.M{"tokenHash": inviteDigest(token)}).Decode(&invite)
	if err == mongo.ErrNoDocuments {
		return result, 404
	}
	if err != nil {
		return result, 503
	}
	kind, id := mapper.Text(invite, "ownerType"), mapper.Text(invite, "eventId")
	err = db.Collection("users").FindOne(ctx, bson.M{"userId": invite["ownerUserId"]}).Decode(&owner)
	if err != nil && err != mongo.ErrNoDocuments {
		return result, 503
	}
	if owner == nil && (kind == "community" || invite["reusable"] == true) {
		return result, 404
	}
	if kind == "community" {
		if code := groups.RequireAdmin(ctx, db, owner, id); code != 200 {
			return result, code
		}
		actor, code := groups.Actor(ctx, db, user)
		if code != 200 {
			return result, code
		}
		if code = bindParticipant(ctx, db, invite, mapper.Text(actor, "userId")); code != 200 {
			return result, code
		}
		if code = groups.ClaimIntegrationInvite(ctx, db, invite, owner, actor, outbox); code != 200 {
			return result, code
		}
		result.Response = bson.M{"eventId": nil, "invitationAvailable": true, "groupId": id, "workspaceGroupId": nil}
		return result, 200
	}
	event, code := claimRecord(ctx, db, invite, owner)
	if code != 200 {
		return result, code
	}
	expired, err := ended(ctx, db, event)
	if err != nil {
		return result, 503
	}
	if workspace, ok := event["workspaceGroupId"].(string); ok && !expired {
		account, status := groups.Actor(ctx, db, user)
		if status != 200 {
			return result, status
		}
		// A bound link must match this account before it can grant workspace membership.
		if bound := invite["claimedUserId"]; bound != nil {
			err = db.Collection("users").FindOne(ctx, bson.M{"workspaceGroupId": workspace, "accountUserId": account["userId"], "userId": bound}).Err()
			if err == mongo.ErrNoDocuments {
				return result, 409
			}
			if err != nil {
				return result, 503
			}
		}
		if owner == nil {
			return result, 404
		}
		user, code = groups.ClaimEventInvite(ctx, db, workspace, owner, account, outbox)
		if code != 200 {
			return result, code
		}
	}
	allowed := false
	if !expired {
		allowed, err = access.EventMemberAllowed(ctx, db, "event.member.invite", id, owner)
		if err != nil {
			return result, 503
		}
		if !allowed && invite["reusable"] != true {
			return result, 403
		}
	}
	actor := mapper.Text(user, "userId")
	if code = bindParticipant(ctx, db, invite, actor); code != 200 {
		return result, code
	}
	if !expired {
		var changed bool
		if allowed {
			changed, code = events.ClaimEventMember(ctx, db, invite, event, actor)
			if changed {
				result.InvitedBy = mapper.Text(owner, "userId")
			}
		} else {
			changed, code = events.RequestSharedJoin(ctx, db, user, id, outbox)
		}
		if code != 200 {
			return result, code
		}
		if changed {
			result.ChangedUser = actor
		}
	}
	result.Response = bson.M{"eventId": id, "invitationAvailable": !expired, "groupId": nil, "workspaceGroupId": event["workspaceGroupId"]}
	return result, 200
}
