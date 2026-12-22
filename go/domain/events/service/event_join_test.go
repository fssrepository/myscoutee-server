package service

import (
	"testing"

	"go.mongodb.org/mongo-driver/v2/bson"
)

func TestJoinAtCapacity(t *testing.T) {
	accepted := bson.M{"userId": "member", "status": "accepted"}
	for _, tc := range []struct {
		name     string
		capacity int
		others   []bson.M
		full     bool
	}{
		{"unlimited", 0, nil, false},
		{"last seat occupied", 1, nil, true},
		{"duplicate membership", 2, []bson.M{accepted}, false},
		{"own reservation", 2, []bson.M{{"userId": "self", "status": "I"}}, false},
		{"organizer only", 2, []bson.M{{"userId": "host", "status": "accepted", "organizerOnly": true}}, false},
		{"pending request", 2, []bson.M{{"userId": "other", "status": "pending", "requestKind": "approval"}}, false},
		{"pending invitation", 2, []bson.M{{"userId": "other", "status": "pending", "requestKind": "invite"}}, true},
		{"invited from waitlist", 2, []bson.M{{"userId": "other", "status": "pending", "requestKind": "waitlist-invite"}}, true},
		{"removed member", 2, []bson.M{{"userId": "other", "status": "removed"}}, false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			rows := append([]bson.M{accepted}, tc.others...)
			if got := joinAtCapacity(bson.M{"capacityTotal": tc.capacity}, rows, "self"); got != tc.full {
				t.Fatalf("full = %t, want %t", got, tc.full)
			}
		})
	}
}

func TestJoinCounterDelta(t *testing.T) {
	active := bson.M{"acceptedMemberUserIds": []string{"self"}}
	pending := bson.M{"pendingRequestMemberUserIds": []string{"self"}}
	invited := bson.M{"invitedMemberUserIds": []string{"self"}}
	for _, tc := range []struct {
		name          string
		before, after bson.M
		want          bson.M
	}{
		{"first join", nil, active, bson.M{"active": 1, "all": 1}},
		{"accept invitation", invited, active, bson.M{"invitations": -1, "active": 1}},
		{"approve request", pending, active, bson.M{"pending": -1, "active": 1}},
		{"leave", active, nil, bson.M{"active": -1, "all": -1}},
		{"replay", active, active, nil},
	} {
		t.Run(tc.name, func(t *testing.T) {
			delta := joinCounterDelta(bson.M{"status": "A"}, tc.before, tc.after, "self")
			if tc.want == nil {
				if delta != nil {
					t.Fatalf("replayed join changed counters: %v", delta)
				}
				return
			}
			event, ok := delta["event"].(bson.M)
			if !ok || delta["chats"] != nil || delta["events"] != tc.want["active"] || delta["invitations"] != tc.want["invitations"] {
				t.Fatalf("unexpected summary: %v", delta)
			}
			for _, key := range []string{"all", "active", "pending", "invitations", "hosting", "drafts", "trash"} {
				if event[key] != tc.want[key] {
					t.Errorf("%s = %v, want %v", key, event[key], tc.want[key])
				}
			}
		})
	}
}
