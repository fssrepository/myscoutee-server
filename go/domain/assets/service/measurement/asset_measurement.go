package measurement

import (
	"github.com/fssrepository/myscoutee-server/go/common/measurement"
	"go.mongodb.org/mongo-driver/v2/bson"
)

func Bookings(window bson.M) measurement.Source {
	return measurement.Source{
		Collection: "assetRequests", Filter: bson.M{"status": "accepted", "booking": bson.M{"$ne": nil}, "userId": bson.M{"$exists": true, "$ne": ""}, "requestedAtIso": window},
		User: "$userId", Action: "book", Timestamp: "$requestedAtIso", ID: bson.M{"$concat": bson.A{"booking:", bson.M{"$toString": "$_id"}}},
	}
}
