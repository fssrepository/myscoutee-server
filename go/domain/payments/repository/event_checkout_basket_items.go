package repository

import (
	"go.mongodb.org/mongo-driver/v2/bson"
	"slices"
)

const BasketItems = "eventCheckoutBasketItems"

var BasketStatuses = []string{"draft", "confirmed", "waiting", "approval-pending", "approved", "pay"}
var ReservationStates = []string{"pending", "active", "failed"}
var DisplayStates = append(slices.Clone(ReservationStates), "succeeded")
var BasketOrder = bson.D{{Key: "selectedDateKey", Value: 1}, {Key: "createdAtIso", Value: 1}, {Key: "itemId", Value: 1}}

func BasketFilter(source any, states []string) bson.M {
	return bson.M{"sourceId": source, "status": bson.M{"$in": BasketStatuses}, "$or": bson.A{
		bson.M{"resultState": bson.M{"$exists": false}}, bson.M{"resultState": bson.M{"$in": states}},
	}}
}
