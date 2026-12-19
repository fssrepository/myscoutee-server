package api

import (
	"github.com/fssrepository/myscoutee-server/go/common/util"
	"go.mongodb.org/mongo-driver/v2/bson"
	"math"
)

func Distance(owner, viewer bson.M) any {
	h, ok := util.HaversineTerm(owner, viewer)
	if !ok {
		return nil
	}
	return math.Round(12742*math.Asin(math.Sqrt(h))*10) / 10
}
