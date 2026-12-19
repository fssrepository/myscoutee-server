package service

import (
	"go.mongodb.org/mongo-driver/v2/bson"
	"testing"
)

func TestScopedBookingWindow(t *testing.T) {
	paid := bson.M{"eventId": "e", "subEventId": "s", "startAtIso": "start", "quantity": 2, "paymentSessionId": "p", "acceptedPolicyIds": bson.A{"policy"}, "totalAmount": 80, "inventoryApplied": true}
	asset := bson.M{"ownerUserId": "owner", "requests": bson.A{bson.M{"_id": "a", "userId": "a", "status": "accepted", "booking": paid}}}
	members := []bson.M{{"id": "a", "userId": "a", "status": "removed"}, {"userId": "b", "status": "pending"}}
	rows, code := replaceScopedRequests(asset, "e", "s", members, nil, "now")
	if code != 200 || len(rows) != 2 || !deletedRequest(rows[0]) || rows[0]["booking"].(bson.M)["paymentSessionId"] != "p" {
		t.Fatal("existing booking was not retired with its payment")
	}
	next := rows[1]["booking"].(bson.M)
	if next["startAtIso"] != "start" || next["quantity"] != 1 || len(next["acceptedPolicyIds"].(bson.A)) != 0 || next["paymentSessionId"] != nil || next["totalAmount"] != nil || next["inventoryApplied"] != nil {
		t.Fatal("incorrect booking for new participant")
	}
}
