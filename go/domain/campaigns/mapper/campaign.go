package mapper

import (
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	profile "github.com/fssrepository/myscoutee-server/go/domain/accounts/api"
	ratings "github.com/fssrepository/myscoutee-server/go/domain/affinity/service"
	"go.mongodb.org/mongo-driver/v2/bson"
)

func ID(row bson.M) string {
	if oid, ok := row["_id"].(bson.ObjectID); ok {
		return oid.Hex()
	}
	id, _ := row["_id"].(string)
	return id
}
func Item(row, owner, viewer bson.M, rating ratings.CampaignRating) bson.M {
	var avatar any
	if images := accounts.ProfileStrings(owner["images"]); len(images) > 0 {
		avatar = images[0]
	}
	attachments := []bson.M{}
	files, _ := row["attachments"].(bson.A)
	for _, file := range files {
		if f, ok := file.(bson.M); ok {
			attachments = append(attachments, bson.M{"url": f["url"], "name": f["name"], "mimeType": f["mimeType"], "sizeBytes": f["sizeBytes"]})
		}
	}
	return bson.M{"id": ID(row), "ownerName": owner["name"], "ownerAvatarUrl": avatar, "ownerCity": owner["city"], "distanceKm": profile.Distance(owner, viewer),
		"workspaceGroupId": row["workspaceGroupId"], "ownerUserId": row["ownerUserId"], "title": row["title"], "description": row["description"], "kind": row["kind"], "category": row["category"], "imageUrls": row["imageUrls"], "attachments": attachments, "status": row["status"], "createdAtIso": row["createdAtIso"], "updatedAtIso": row["updatedAtIso"], "version": row["version"], "viewerRating": rating.Score, "viewerRatingSnapshot": rating.Snapshot, "ownCounters": nil}
}
