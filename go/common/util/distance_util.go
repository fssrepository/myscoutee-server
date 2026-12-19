package util

import (
	"go.mongodb.org/mongo-driver/v2/bson"
	"math"
)

func coordinate(v any) (float64, bool) {
	switch x := v.(type) {
	case float64:
		return x, !math.IsNaN(x) && !math.IsInf(x, 0)
	case int32:
		return float64(x), true
	case int64:
		return float64(x), true
	case int:
		return float64(x), true
	}
	return 0, false
}

func HaversineTerm(from, to bson.M) (float64, bool) {
	a, _ := from["locationCoordinates"].(bson.M)
	b, _ := to["locationCoordinates"].(bson.M)
	latA, ok1 := coordinate(a["latitude"])
	lonA, ok2 := coordinate(a["longitude"])
	latB, ok3 := coordinate(b["latitude"])
	lonB, ok4 := coordinate(b["longitude"])
	if !ok1 || !ok2 || !ok3 || !ok4 {
		return 0, false
	}
	const rad = math.Pi / 180
	lat, lon := math.Sin((latB-latA)*rad/2), math.Sin((lonB-lonA)*rad/2)
	h := min(1, max(0, lat*lat+math.Cos(latA*rad)*math.Cos(latB*rad)*lon*lon))
	return h, true
}

func HaversineMeters(from, to bson.M) (float64, bool) {
	h, ok := HaversineTerm(from, to)
	if !ok {
		return 0, false
	}
	return 6371000 * 2 * math.Atan2(math.Sqrt(h), math.Sqrt(1-h)), true
}
