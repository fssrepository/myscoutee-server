package config

import (
	"context"

	"github.com/fssrepository/myscoutee-server/go/domain/payments/repository"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

func EnsureBasketIndexes(ctx context.Context, db *mongo.Database) error {
	_, err := db.Collection(repository.BasketItems).Indexes().CreateMany(ctx, []mongo.IndexModel{
		{Keys: bson.D{{Key: "userId", Value: 1}, {Key: "sourceId", Value: 1}, {Key: "status", Value: 1}, {Key: "updatedAtIso", Value: -1}}, Options: options.Index().SetName("checkout_basket_user_source_status")},
		{Keys: bson.D{{Key: "userId", Value: 1}, {Key: "sourceId", Value: 1}, {Key: "status", Value: 1}, {Key: "resultState", Value: 1}, {Key: "updatedAtIso", Value: -1}}, Options: options.Index().SetName("checkout_basket_user_source_result_status")},
		{Keys: bson.D{{Key: "expiresAtIso", Value: 1}, {Key: "status", Value: 1}}, Options: options.Index().SetName("checkout_basket_expiry_status")},
		{Keys: bson.D{{Key: "itemId", Value: 1}}, Options: options.Index().SetName("checkout_basket_item_id").SetSparse(true)},
		{Keys: bson.D{{Key: "userId", Value: 1}, {Key: "sourceId", Value: 1}, {Key: "itemId", Value: 1}}, Options: options.Index().SetName("checkout_basket_active_user_source_item").SetUnique(true).SetPartialFilterExpression(bson.M{"reservationActive": true})},
	})
	return err
}
