package measurement

import (
	"github.com/fssrepository/myscoutee-server/go/common/measurement"
	"go.mongodb.org/mongo-driver/v2/bson"
)

func Rates(window bson.M) measurement.Source {
	return measurement.Source{
		Collection: "userRates", Filter: bson.M{"scoreGiven": bson.M{"$gt": 0}, "$or": bson.A{bson.M{"updatedDate": window}, bson.M{"updatedDate": bson.M{"$in": bson.A{nil, ""}}, "createdDate": window}}},
		User: "$ownerUserId", Action: "rate", Timestamp: bson.M{"$cond": bson.A{bson.M{"$in": bson.A{"$updatedDate", bson.A{nil, ""}}}, "$createdDate", "$updatedDate"}}, ID: bson.M{"$toString": "$_id"},
	}
}
