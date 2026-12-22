//go:build integration

package controller

import (
	"slices"
	"testing"

	"go.mongodb.org/mongo-driver/v2/bson"

	auth "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/controller"
	chat "github.com/fssrepository/myscoutee-base/server/go/domain/chat/controller"
	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/dto"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	chatconfig "github.com/fssrepository/myscoutee-server/go/domain/chat/config"
	"github.com/fssrepository/myscoutee-server/go/domain/events/service"
	groups "github.com/fssrepository/myscoutee-server/go/domain/groups/service"
	"github.com/fssrepository/myscoutee-server/go/internal/testdb"
)

func TestScheduledRandomRooms(t *testing.T) {
	ctx := t.Context()
	db := testdb.Open(t)
	client := testdb.Redis(t)
	if err := service.EnsurePlanIndex(ctx, db); err != nil {
		t.Fatal(err)
	}
	box := jobs.Outbox{DB: db, Demo: true, Routing: jobs.Routing{Workspaces: groups.NotificationWorkspaces}}
	state := chat.ClientState(&auth.Auth{Notifications: box.Routing}, client, chatconfig.Presentation())
	syncChat := RoomChat(state.Chats(db, true, false, nil))
	scheduler := Scheduler()
	registry := &jobs.NotificationRuleRegistry{DB: db, Demo: true, Redis: client}

	testdb.Insert(t, db, "communityGroups", bson.M{"_id": "office", "groupType": "work"})
	for _, id := range []string{"a", "b", "hidden", "waiting"} {
		visibility := "public"
		if id == "hidden" {
			visibility = "friends only"
		}
		testdb.Insert(t, db, "users", bson.M{"userId": id, "name": id, "profileStatus": visibility})
	}
	for _, peer := range []string{"b", "hidden", "waiting"} {
		testdb.Insert(t, db, "userAffinityEdges", bson.M{"leftUserId": "a", "rightUserId": peer, "edgeWeight": 1.0})
	}
	for _, id := range []string{"selected", "other", "work", "small", "inactive"} {
		event := bson.M{"sourceId": id, "status": "A", "title": "Meet", "capacityMax": 4,
			"subEvents": bson.A{bson.M{"id": "stage", "stageStatus": "A", "tournamentGroupCapacityMin": 2, "tournamentGroupCapacityMax": 2}}}
		if id == "work" {
			event["workspaceGroupId"] = "office"
		}
		if id == "inactive" {
			event["status"] = "D"
		}
		testdb.Insert(t, db, "events", event)
		for _, uid := range []string{"a", "b", "hidden", "waiting"} {
			status := "accepted"
			if uid == "waiting" || uid == "b" && id == "small" {
				status = "pending"
			}
			testdb.Insert(t, db, "activityMembers", bson.M{"ownerType": "event", "ownerId": id, "userId": uid, "status": status})
		}
	}
	// The midnight slot is already due at every time of day. Only the selected
	// event has two public participants and belongs to the global job.
	testdb.Insert(t, db, "notificationRuleConfigs", bson.M{
		"ruleKey": service.RandomRule, "enabled": true, "triggerKind": "scheduled_process",
		"timing":     bson.M{"mode": "interval", "time": "00:00", "timezone": "UTC", "intervalAmount": 1, "intervalUnit": "days"},
		"parameters": bson.A{bson.M{"key": "jobs.process.randomGroups.sourceEventIds", "textValue": "selected,work; small inactive"}},
	})
	run := func() {
		t.Helper()
		if err := scheduler.RunRandomGroups(ctx, registry, box, syncChat); err != nil {
			t.Fatal(err)
		}
	}
	run()
	rule := jobs.JobRule{Registry: registry, Key: service.RandomRule}
	config, err := rule.Find(ctx)
	if err != nil || config == nil || config.RunState == nil {
		t.Fatalf("missing job result: %v", err)
	}
	result := config.RunState
	if result.LastRunCount == nil {
		t.Fatal("missing scheduled count")
	}
	if result.LastRunStatus != "completed" || *result.LastRunCount != 2 {
		t.Fatalf("expected two affected people, got %d (%s)", *result.LastRunCount, result.LastRunStatus)
	}
	run()
	testdb.Count(t, db, "notificationRuleConfigs", bson.M{"runState.lastRunAtIso": result.LastRunAtISO, "runHistory": bson.M{"$size": 1}}, 1)

	// Force a second eligible pass through the same job body, independent of the clock.
	plans, affected, err := scheduler.AssignRandomGroups(ctx, box, &jobs.JobRun{JobRule: rule, Config: config}, syncChat)
	if err != nil || plans != 1 || affected != 2 {
		t.Fatalf("repeat: rooms=%d users=%d err=%v", plans, affected, err)
	}
	const room = "random-room:selected:stage:stage:group:1"
	members := bson.A{"a", "b"}
	testdb.Count(t, db, "events", bson.M{"eventType": "random-room"}, 1)
	testdb.Count(t, db, "events", bson.M{"sourceId": room, "visibility": "Invitation only", "acceptedMembers": 2, "acceptedMemberUserIds": members, "full": true}, 1)
	testdb.Count(t, db, "activityMembers", bson.M{"ownerId": room, "status": "accepted"}, 2)
	testdb.Count(t, db, "schedulerPlanMarkers", bson.M{"ownerId": room, "userIds": members}, 1)
	testdb.Count(t, db, "chats", bson.M{"id": room, "channelType": "mainEvent", "memberIds": members, "unread": 1}, 2)
	testdb.Count(t, db, "users", bson.M{"userId": bson.M{"$in": members}, "activities.chats": 1, "activities.chat.all": 1, "activities.chat.event": 1}, 2)
	testdb.Count(t, db, "chatMessages", bson.M{"chatId": room}, 1)
	testdb.Count(t, db, "notificationOutbox", bson.M{"notificationType": service.RandomRule}, 1)
	testdb.Count(t, db, "userNotifications", bson.M{"kind": service.RandomRule, "sourceId": room, "actionPath": "/game"}, 2)
	for _, id := range []string{"a", "b", "hidden", "waiting"} {
		chats := state.Chats(db, true, false, bson.M{"userId": id})
		snapshot, code := chats.Require(ctx, room)
		inbox := jobs.Inbox{DB: db, Recipient: id}
		unread, err := inbox.Unread(ctx)
		if err != nil {
			t.Fatal(err)
		}
		if id == "hidden" || id == "waiting" {
			if code != 404 || unread != 0 {
				t.Errorf("excluded %s: chat=%d unread=%d", id, code, unread)
			}
			continue
		}
		if code != 200 || snapshot.Viewer == nil || snapshot.Viewer.OwnerUserID != id || !slices.Equal(snapshot.Viewer.MemberIDs, []string{"a", "b"}) || unread != 1 {
			t.Errorf("member %s: chat=%d unread=%d", id, code, unread)
		}
	}
	viewer := state.Chats(db, true, false, bson.M{"userId": "a"})
	for range 2 {
		if _, status := viewer.Messages(ctx, room, "", "", 10, true); status != 200 {
			t.Fatalf("read first message page: %d", status)
		}
	}
	for id, unread := range map[string]int{"a": 0, "b": 1} {
		testdb.Count(t, db, "chats", bson.M{"id": room, "ownerUserId": id, "unread": unread}, 1)
		testdb.Count(t, db, "users", bson.M{"userId": id, "activities.chats": unread, "activities.chat.all": unread, "activities.chat.event": unread}, 1)
	}
}

// A normal reply clears only the sender's previous unread count. Editing
// the reply must change both previews without recording another delivery.
func TestRoomReplyAndEdit(t *testing.T) {
	ctx := t.Context()
	db := testdb.Open(t)
	client := testdb.Redis(t)
	state := chat.ClientState(&auth.Auth{}, client, chatconfig.Presentation())
	for _, key := range []string{"chat.message.create", "chat.message.edit"} {
		testdb.Insert(t, db, "accessPolicyDefinitions", bson.M{
			"policyKey": key, "permission": key, "resourceType": "chat", "status": "active",
			"required": bson.A{"actorMatchesSubject", "noExplicitDeny", "actorCanAccessChat"},
		})
	}
	for _, id := range []string{"a", "b"} {
		testdb.Insert(t, db, "users", bson.M{"userId": id, "name": id, "status": "A", "profileStatus": "public"})
	}
	member := state.Chats(db, true, false, bson.M{"userId": "a", "name": "Alice"})
	room := service.RoomAssignment{Room: bson.M{"sourceId": "room", "eventType": "random-room"}, Members: []string{"a", "b"}}
	body, kind := room.Welcome(nil)
	if status := RoomChat(member)(ctx, room, body, kind); status != 200 {
		t.Fatalf("room setup: %d", status)
	}
	var id string
	for range 2 {
		reply, status := member.WriteMessage(ctx, "room", "", "send", "", "reply-1", dto.MessageRequest{Text: "Hello"})
		if status != 200 {
			t.Fatalf("send: %d", status)
		}
		id, _ = reply["id"].(string)
	}
	peer := state.Chats(db, true, false, bson.M{"userId": "b", "name": "Bea"})
	if _, status := peer.WriteMessage(ctx, "room", id, "edit", "", "", dto.MessageRequest{Text: "other edit"}); status != 403 {
		t.Fatalf("editing another user's reply: %d", status)
	}
	if _, status := member.WriteMessage(ctx, "room", id, "edit", "", "", dto.MessageRequest{Text: "Edited"}); status != 200 {
		t.Fatalf("edit: %d", status)
	}
	testdb.Count(t, db, "chatMessages", bson.M{"chatId": "room"}, 2)
	for owner, unread := range map[string]int{"a": 0, "b": 2} {
		testdb.Count(t, db, "chats", bson.M{"ownerUserId": owner, "id": "room", "unread": unread, "lastMessage": "Edited", "lastSenderId": "a"}, 1)
		testdb.Count(t, db, "users", bson.M{"userId": owner, "activities.chats": unread, "activities.chat.event": unread}, 1)
	}
}
