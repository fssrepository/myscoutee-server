package repository

import (
	"cmp"
	"context"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"strings"
)

type ProfileStatistics struct {
	Status, Visibility, Genders map[string]int64
	Active, Names, GraphGenders map[string]string
}

// The graph and the profile counters use the same users with different eligibility rules.
func ReadProfileStatistics(ctx context.Context, db *mongo.Database, group *string) (ProfileStatistics, error) {
	p := ProfileStatistics{map[string]int64{}, map[string]int64{}, map[string]int64{}, map[string]string{}, map[string]string{}, map[string]string{}}
	cur, err := db.Collection("users").Find(ctx, bson.M{"workspaceGroupId": group}, options.Find().SetProjection(bson.M{"userId": 1, "profileStatus": 1, "status": 1, "hostTier": 1, "name": 1, "gender": 1}))
	if err != nil {
		return p, err
	}
	defer cur.Close(ctx)
	for cur.Next(ctx) {
		var u struct {
			ID            store.MongoID `bson:"_id"`
			UserID        string        `bson:"userId"`
			ProfileStatus string        `bson:"profileStatus"`
			Status        string        `bson:"status"`
			Tier          string        `bson:"hostTier"`
			Name          string        `bson:"name"`
			Gender        string        `bson:"gender"`
		}
		if err := cur.Decode(&u); err != nil {
			return p, err
		}
		id := strings.TrimSpace(u.UserID)
		gender := strings.ToLower(strings.TrimSpace(u.Gender))
		if id != "" {
			p.Names[id] = cmp.Or(strings.TrimSpace(u.Name), id)
			switch gender {
			case "woman", "female", "no", "nő":
				p.GraphGenders[id] = "female"
			case "man", "male", "ferfi", "férfi":
				p.GraphGenders[id] = "male"
			}
		}
		if strings.HasPrefix(cmp.Or(string(u.ID), id), "admin-demo-") {
			continue
		}
		status := strings.ToLower(strings.TrimSpace(u.ProfileStatus))
		if status == "" {
			switch strings.ToUpper(strings.TrimSpace(u.Status)) {
			case "D":
				status = "deleted"
			case "B":
				status = "blocked"
			case "I":
				status = "inactive"
			case "F":
				status = "friends only"
			case "H":
				status = "host only"
			default:
				status = "public"
			}
		}
		p.Status[status]++
		if status != "public" && status != "friends only" && status != "host only" {
			continue
		}
		p.Visibility[status]++
		if id = cmp.Or(id, string(u.ID)); id != "" {
			p.Active[id] = status
		}
		switch strings.ToLower(strings.TrimSpace(u.Tier)) {
		case "admin", "operator":
			continue
		}
		switch gender {
		case "woman", "female":
			p.Genders["female"]++
		case "man", "male":
			p.Genders["male"]++
		default:
			p.Genders["other"]++
		}
	}
	return p, cur.Err()
}

func adminProfiles(group *string) bson.M {
	return bson.M{"workspaceGroupId": group, "userId": bson.M{"$type": "string", "$ne": ""}, "$or": bson.A{bson.M{"hostTier": "Admin"}, bson.M{"userId": bson.M{"$in": bson.A{"admin-demo-ava", "admin-demo-noel"}}}}}
}
func HasAdminProfiles(ctx context.Context, db *mongo.Database, group *string) (bool, error) {
	err := db.Collection("users").FindOne(ctx, adminProfiles(group), options.FindOne().SetProjection(bson.M{"_id": 1})).Err()
	if err == mongo.ErrNoDocuments {
		return false, nil
	}
	return err == nil, err
}

func RefreshAdminProfiles(ctx context.Context, db *mongo.Database, group *string, jobs, metrics int32) error {
	filter := adminProfiles(group)
	filter["$and"] = bson.A{bson.M{"$or": bson.A{bson.M{"activities.adminJobs": bson.M{"$ne": jobs}}, bson.M{"activities.adminMetrics": bson.M{"$ne": metrics}}}}}
	// Avoid replacing any activity counters written concurrently by another service.
	_, err := db.Collection("users").UpdateMany(ctx, filter, mongo.Pipeline{{{Key: "$set", Value: bson.M{"activities": bson.M{"$mergeObjects": bson.A{"$activities", bson.M{"adminJobs": jobs, "adminMetrics": metrics}}}}}}})
	return err
}
