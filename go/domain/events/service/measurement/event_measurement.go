package measurement

import (
	"github.com/fssrepository/myscoutee-server/go/common/measurement"
	"go.mongodb.org/mongo-driver/v2/bson"
)

func Joins(window bson.M) measurement.Source {
	return measurement.Source{
		Collection: "activityMembers", Filter: bson.M{"ownerType": "event", "status": "accepted", "actionAtIso": window},
		User: "$userId", Action: "join", Timestamp: "$actionAtIso", ID: bson.M{"$concat": bson.A{"event:", "$ownerId", ":", bson.M{"$toString": "$_id"}}},
	}
}
func Hosts(window bson.M) measurement.Source {
	return measurement.Source{
		Collection: "events", Filter: bson.M{"status": "A", "generated": bson.M{"$ne": true}, "creatorUserId": bson.M{"$exists": true, "$ne": ""}, "createdDate": window},
		User: "$creatorUserId", Action: "host", Timestamp: "$createdDate", ID: bson.M{"$concat": bson.A{"event:", bson.M{"$ifNull": bson.A{"$sourceId", bson.M{"$toString": "$_id"}}}}},
	}
}
