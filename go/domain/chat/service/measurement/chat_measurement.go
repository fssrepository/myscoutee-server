package measurement

import (
	"github.com/fssrepository/myscoutee-server/go/common/measurement"
	"go.mongodb.org/mongo-driver/v2/bson"
)

func Messages(window bson.M) measurement.Source {
	return measurement.Source{
		Collection: "chatMessages", Filter: bson.M{"sentAtIso": window, "senderAvatar.id": bson.M{"$exists": true, "$ne": ""}, "deletedAtIso": bson.M{"$in": bson.A{nil, ""}}},
		User: "$senderAvatar.id", Action: "message", Timestamp: "$sentAtIso", ID: bson.M{"$concat": bson.A{"chat:", "$chatId", ":", "$id"}},
	}
}
