package service

import (
	"context"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	media "github.com/fssrepository/myscoutee-base/server/go/domain/media/service"
)

func PurgeOwnedMedia(ctx context.Context, p *accounts.PurgeContext) ([]string, error) {
	assets, err := store.Find[bson.M](ctx, p.DB.Collection("assets"), bson.M{"ownerUserId": p.Job.UserID}, options.Find().SetProjection(bson.M{"assetId": 1, "imageUrl": 1}))
	if err != nil {
		return nil, err
	}
	var ids []string
	for _, asset := range assets {
		if id, ok := asset["assetId"].(string); ok && id != "" {
			ids = append(ids, id)
		}
	}
	if err = p.RememberOwned(ctx, nil, ids); err != nil {
		return nil, err
	}
	return ids, DeleteAssetMedia(ctx, p.Storage, assets)
}

func DeleteAssetMedia(ctx context.Context, storage media.Storage, assets []bson.M) error {
	for _, asset := range assets {
		ref, _ := asset["imageUrl"].(string)
		if err := storage.Delete(ctx, ref); err != nil {
			return err
		}
	}
	return nil
}

func DeleteOwnedRecords(ctx context.Context, db *mongo.Database, user string, ids []string) error {
	if len(ids) == 0 {
		return nil
	}
	_, err := db.Collection("assets").DeleteMany(ctx, bson.M{"assetId": bson.M{"$in": ids}, "ownerUserId": user})
	return err
}

func PurgeRequests(ctx context.Context, db *mongo.Database, user string) error {
	_, err := db.Collection("assets").UpdateMany(ctx, bson.M{"requests.userId": user}, bson.M{"$pull": bson.M{"requests": bson.M{"userId": user}}})
	return err
}
