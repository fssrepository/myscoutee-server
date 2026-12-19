package service

import (
	"cmp"
	"context"
	"slices"
	"strconv"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-server/go/domain/events/algorithm/gen"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
)

const roomSender = "MyScoutee System"
const randomImage = "/media/public?key=images/system/random-room-default.webp"
const tournamentImage = "/media/public?key=images/system/tournament-room/v1/large.webp"

type RoomAssignment struct {
	Room    bson.M
	Members []string
	Changed bool
}

func (r RoomAssignment) Welcome(event bson.M) (string, string) {
	if r.Room["eventType"] == "tournament-room" {
		return "Welcome to your tournament group for " + cmp.Or(memberText(event, "title"), "your tournament") + ". Use this chat to coordinate with your group and follow stage updates.", "tournament-room-welcome"
	}
	return "Welcome! We matched you here by affinity and past interactions. Leave anytime. Set visibility to non-public in Global Settings to stop future Random Rooms.", "random-room-welcome"
}

func materializedRoom(source, current bson.M, target gen.GroupTarget, tournament bool, now string) bson.M {
	ordinal := strconv.Itoa(max(1, target.Ordinal))
	start := cmp.Or(memberText(source, "startAtIso"), now)
	row := bson.M{
		"syncKey": "scheduler:random-room:" + target.OwnerID, "sourceId": target.OwnerID, "ownerUserId": nil, "status": "A", "admins": bson.A{},
		"avatar": "SY", "title": "Random Room R" + ordinal, "subtitle": "System-generated affinity room.", "timeframe": memberText(source, "timeframe"), "inviter": nil,
		"unread": accounts.Count(current["unread"]), "activity": accounts.Count(current["activity"]), "expired": false,
		"creatorUserId": nil, "organizerUserId": nil, "creatorName": roomSender, "creatorInitials": "SY", "creatorGender": nil, "creatorCity": nil,
		"visibility": "Invitation only", "blindMode": "Open Event", "startAtIso": start, "endAtIso": cmp.Or(memberText(source, "endAtIso"), start),
		"imageUrl": randomImage, "sourceLink": nil, "location": memberText(source, "location"),
		"capacityMin": target.Range.Min, "capacityMax": target.Range.Max, "capacityTotal": max(target.Range.Max, accounts.Count(current["acceptedMembers"])),
		"full": current["full"] == true, "autoInviter": false, "frequency": "One-time", "ticketing": false, "approvalRequired": false,
		"pricing": nil, "policiesEnabled": false, "policies": bson.A{}, "slotsEnabled": false, "slotTemplates": bson.A{},
		"parentEventId": nil, "slotTemplateId": nil, "generated": tournament, "eventType": "random-room", "upcomingSlots": bson.A{},
		"acceptedMembers": accounts.Count(current["acceptedMembers"]), "pendingMembers": accounts.Count(current["pendingMembers"]),
		"acceptedMemberUserIds": accounts.ProfileStrings(current["acceptedMemberUserIds"]), "pendingMemberUserIds": accounts.ProfileStrings(current["pendingMemberUserIds"]),
		"invitedMemberUserIds": bson.A{}, "pendingRequestMemberUserIds": bson.A{}, "topics": bson.A{"#RandomRoom", "#System"},
		"subEventsEnabled": false, "subEvents": bson.A{}, "subEventDefinitions": bson.A{}, "mode": "Casual",
		"createdDate": cmp.Or(memberText(current, "createdDate"), now), "createdUser": cmp.Or(memberText(current, "createdUser"), "scheduler"), "updatedUser": "scheduler", "updatedDate": now,
		"version": eventRevision(current["version"]) + 1,
	}
	for _, k := range []string{"workspaceGroupId", "campaignId", "distanceKm", "locationCoordinates", "locationGeo"} {
		row[k] = source[k]
	}
	for _, k := range []string{"rating", "boost", "affinity"} {
		row[k] = current[k]
		if current == nil {
			row[k] = 0.0
		}
	}
	if tournament {
		row["avatar"], row["imageUrl"], row["title"] = tournamentImage, tournamentImage, "Tournament Group R"+ordinal
		row["subtitle"] = "Tournament group for " + cmp.Or(memberText(source, "title"), "the parent event") + "."
		row["organizerUserId"], row["creatorName"] = memberText(source, "creatorUserId"), cmp.Or(memberText(source, "creatorName"), roomSender)
		for _, k := range []string{"creatorInitials", "creatorGender", "creatorCity"} {
			row[k] = memberText(source, k)
		}
		row["parentEventId"] = memberText(source, "sourceId")
		row["eventType"], row["topics"], row["mode"] = "tournament-room", bson.A{"#Tournament", "#Competition"}, "Tournament"
	}
	return row
}

func exactMembership(rows []bson.M, ids []string) (bool, []string) {
	expected := map[string]bool{}
	for _, id := range ids {
		expected[id] = true
	}
	previous := []string{}
	exact := true
	for _, m := range rows {
		if slices.Contains([]string{"deleted", "removed", "suppressed"}, memberStatus(m)) {
			continue
		}
		uid := memberText(m, "userId")
		if memberStatus(m) != "accepted" {
			exact = false
			continue
		}
		if !expected[uid] || m["organizerOnly"] == true {
			exact = false
		}
		previous = append(previous, uid)
		delete(expected, uid)
	}
	return exact && len(expected) == 0, previous
}

func (s EventScheduler) MaterializeRoom(ctx context.Context, db *mongo.Database, event bson.M, plan gen.GroupPlan, tournament bool) (RoomAssignment, int) {
	id := plan.Target.OwnerID
	var empty RoomAssignment
	if id == "" {
		return empty, 409
	}
	lock := eventJoinLock(id)
	lock.Lock()
	defer lock.Unlock()
	coll := db.Collection("events")
	old, err := store.One[bson.M](coll.FindOne(ctx, bson.M{"syncKey": "scheduler:random-room:" + id}))
	if err != nil {
		return empty, 503
	}
	var prev bson.M
	if old != nil {
		prev = *old
	}
	now := util.ISO(time.Now())
	room := materializedRoom(event, prev, plan.Target, tournament, now)
	rows, err := store.Find[bson.M](ctx, db.Collection("activityMembers"), bson.M{"ownerType": "event", "ownerId": id})
	if err != nil {
		return empty, 503
	}
	ids := util.DistinctIDs(plan.Members)
	same, former := exactMembership(rows, ids)
	if !same {
		if code := syncAcceptedOwnerMembers(ctx, db, "event", id, "scheduler", ids, rows, now); code != 200 {
			return empty, code
		}
		total := max(len(ids), accounts.Count(room["capacityTotal"]))
		room["capacityTotal"], room["full"] = total, total > 0 && len(ids) >= total
		room["acceptedMembers"], room["pendingMembers"] = len(ids), 0
		room["acceptedMemberUserIds"], room["pendingMemberUserIds"] = ids, bson.A{}
	}
	if prev == nil {
		if _, err = coll.InsertOne(ctx, room); mongo.IsDuplicateKeyError(err) {
			return empty, 409
		}
	} else {
		var result *mongo.UpdateResult
		result, err = coll.UpdateOne(ctx, bson.M{"_id": prev["_id"], "version": prev["version"]}, bson.M{"$set": room})
		if err == nil && result.MatchedCount == 0 {
			return empty, 409
		}
	}
	if err != nil {
		return empty, 503
	}
	if !tournament {
		if !same && s.Refresh(ctx, db, util.DistinctIDs(append(former, ids...))) != nil {
			return empty, 503
		}
		if syncMainRuntime(ctx, db, room, now, "scheduler", true) != nil {
			return empty, 503
		}
	}
	return RoomAssignment{room, ids, !same}, 200
}
