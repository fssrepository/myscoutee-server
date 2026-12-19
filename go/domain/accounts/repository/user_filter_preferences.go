package repository

import (
	"context"
	"time"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"github.com/fssrepository/myscoutee-server/go/domain/accounts/dto"
)

func Preferences(ctx context.Context, db *mongo.Database, id string) (*dto.UserGameFilterPreferences, error) {
	row, err := store.One[dto.UserGameFilterPreferences](db.Collection("userFilterPreferences").FindOne(ctx, bson.M{"userId": id}))
	if row != nil {
		row.Normalize()
	}
	return row, err
}

func SavePreferences(ctx context.Context, db *mongo.Database, id string, p *dto.UserGameFilterPreferences) error {
	if id == "" || p == nil {
		return nil
	}
	p.Normalize()
	raw, err := bson.Marshal(p)
	if err != nil {
		return err
	}
	var update bson.M
	if err = bson.Unmarshal(raw, &update); err != nil {
		return err
	}
	now := util.ISO(time.Now())
	update["updatedDate"] = now
	update["updatedUser"] = id
	_, err = db.Collection("userFilterPreferences").UpdateOne(ctx, bson.M{"userId": id}, bson.M{"$set": update, "$setOnInsert": bson.M{"createdDate": now, "createdUser": id, "syncKey": util.UUID()}}, options.UpdateOne().SetUpsert(true))
	return err
}
