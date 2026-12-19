package service

import (
	"context"
	"strings"
	"time"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	affinity "github.com/fssrepository/myscoutee-server/go/domain/affinity/service"
)

func Experiences(ctx context.Context, db *mongo.Database, id string) (bson.A, error) {
	profile, err := store.One[bson.M](db.Collection("userExperienceProfiles").FindOne(ctx, bson.M{"userId": id}))
	result := bson.A{}
	if err != nil || profile == nil {
		return result, err
	}
	return normalizeEntries(list((*profile)["entries"])), nil
}

func normalizeEntries(values bson.A) bson.A {
	result := bson.A{}
	for _, item := range values {
		row := doc(item)
		if row == nil {
			continue
		}
		v := bson.M{}
		for _, k := range strings.Fields("id type title org city dateFrom dateTo description") {
			v[k] = text(row, k)
		}
		if v["id"] == "" {
			v["id"] = text(row, "_id")
		}
		switch v["type"] {
		case "School", "Online Session", "Additional Project":
		default:
			v["type"] = "Workspace"
		}
		if v["dateTo"] == "" {
			v["dateTo"] = "Present"
		}
		result = append(result, v)
	}
	return result
}

func SaveExperiences(ctx context.Context, db *mongo.Database, u bson.M, entries bson.A) (bson.A, error) {
	values := normalizeEntries(entries)
	for _, item := range values {
		row := doc(item)
		if row["id"] == "" {
			row["id"] = "exp-" + util.UUID()
		}
	}
	_, err := db.Collection("userExperienceProfiles").UpdateOne(ctx, bson.M{"userId": u["userId"]}, bson.M{"$set": bson.M{"entries": values, "updatedAtIso": util.ISO(time.Now())}}, options.UpdateOne().SetUpsert(true))
	if err != nil {
		return nil, err
	}
	return values, affinity.UserChanged(ctx, db, u)
}
