package mapper

import "go.mongodb.org/mongo-driver/v2/bson"

func FeedPost(post bson.M, status any, counts bson.M) bson.M {
	meters, _ := post["distanceMeters"].(float64)
	return bson.M{"id": post["_id"], "creatorUserId": post["creatorUserId"], "creatorName": post["creatorName"], "creatorAvatarUrl": post["creatorAvatarUrl"], "createdAtIso": post["createdAtIso"], "imageUrls": post["imageUrls"], "imageDetails": post["imageDetails"], "distanceKm": meters / 1000, "moderationStatus": status, "feedCounters": counts}
}
