package service

import (
	"context"

	"go.mongodb.org/mongo-driver/v2/bson"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
)

func PurgeIdeaPosts(ctx context.Context, p *accounts.PurgeContext) error {
	user := p.Job.UserID
	c := p.DB.Collection("ideaPosts")
	posts, err := store.Find[bson.M](ctx, c, bson.M{"$or": bson.A{bson.M{"createdUser": user}, bson.M{"updatedUser": user}, bson.M{"trashedByUserId": user}}})
	if err != nil {
		return err
	}
	var ids bson.A
	for _, post := range posts {
		ids = append(ids, post["_id"])
		cover, _ := post["imageUrl"].(string)
		for _, ref := range append([]string{cover}, accounts.ProfileStrings(post["imageUrls"])...) {
			if err = p.Storage.Delete(ctx, ref); err != nil {
				return err
			}
		}
	}
	if len(ids) > 0 {
		_, err = c.DeleteMany(ctx, bson.M{"_id": bson.M{"$in": ids}})
	}
	return err
}
