package service

import (
	"slices"
	"testing"

	"go.mongodb.org/mongo-driver/v2/bson"
)

func TestRandomRoomRosterExcludesNonParticipants(t *testing.T) {
	rows := []bson.M{
		{"userId": "a", "status": "accepted"}, {"userId": "b", "status": "accepted"},
		{"userId": "host", "status": "accepted", "organizerOnly": true},
		{"userId": "c", "status": "pending"}, {"userId": "d", "status": "removed"},
		{"userId": "a", "status": "accepted"},
	}
	accepted, pending := orderedMemberIDs(rows, nil, nil)
	if !slices.Equal(accepted, []string{"a", "b"}) || !slices.Equal(pending, []string{"c"}) {
		t.Fatalf("accepted = %v, pending = %v", accepted, pending)
	}
}

func TestRandomRoomReplayDetectsRealMembershipChanges(t *testing.T) {
	for _, tc := range []struct {
		name  string
		extra bson.M
		same  bool
	}{
		{"historical removal", bson.M{"userId": "c", "status": "removed"}, true},
		{"pending invitation", bson.M{"userId": "c", "status": "pending"}, false},
		{"additional participant", bson.M{"userId": "c", "status": "accepted"}, false},
		{"duplicate membership", bson.M{"userId": "a", "status": "accepted"}, false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			rows := []bson.M{{"userId": "b", "status": "accepted"}, {"userId": "a", "status": "accepted"}, tc.extra}
			same, _ := exactMembership(rows, []string{"a", "b"})
			if same != tc.same {
				t.Fatalf("unchanged = %v, want %v", same, tc.same)
			}
		})
	}
}

func TestRandomRoomsRequireAnActiveStageAfterThePreviousOneFinishes(t *testing.T) {
	pool := stagePool{accepted: []string{"a", "b"}, stages: []bson.M{{"id": "first", "stageStatus": "A"}, {"id": "next", "stageStatus": "A"}}}
	if pool.eligible(1) != nil {
		t.Fatal("assigned a later stage while the first was active")
	}
	pool.stages[0]["stageStatus"] = "F"
	if pool.eligible(0) != nil || !slices.Equal(pool.eligible(1), pool.accepted) {
		t.Fatal("non-tournament handoff lost the accepted roster")
	}
}
