package controller

import (
	"testing"

	shared "github.com/fssrepository/myscoutee-server/go/common/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/events/dto"
	"go.mongodb.org/mongo-driver/v2/bson"
)

func TestSyncEventRequiresOriginalBookingSlot(t *testing.T) {
	booked := bson.M{"slotSourceId": "slot"}
	slot := &shared.EventSlotOccurrence{ID: new(" slot ")}
	for _, tc := range []struct {
		name    string
		payment bson.M
		next    *shared.EventSlotOccurrence
		want    bool
	}{
		{"same slot on retry", booked, slot, true},
		{"omitted slot", booked, nil, false},
		{"other slot", booked, &shared.EventSlotOccurrence{ID: new("other")}, false},
		{"added slot", bson.M{}, slot, false},
		{"event without slots", bson.M{}, nil, true},
		{"unknown session", nil, nil, false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			if got := matchesBookingSlot(tc.payment, &dto.EventSyncRequest{NextSlot: tc.next}); got != tc.want {
				t.Fatalf("slot matches = %t, want %t", got, tc.want)
			}
		})
	}
}
