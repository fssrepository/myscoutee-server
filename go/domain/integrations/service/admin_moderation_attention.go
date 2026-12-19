package service

import (
	"context"
	"time"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

type globalStatistics struct {
	GeneratedAt *string                     `bson:"generatedAtIso"`
	Genders     map[string]int64            `bson:"activeProfileGenders"`
	Daily       map[string]map[string]int64 `bson:"dailyActivity"`
}

func (s globalStatistics) summary(today time.Time) bson.M {
	var active, week, month int64
	ready := s.Genders != nil
	if !ready {
		s.Genders = map[string]int64{}
	}
	for _, n := range s.Genders {
		active += n
	}
	for i := 0; i < 30; i++ {
		n := s.Daily[today.AddDate(0, 0, -i).Format(time.DateOnly)]["registrations"]
		if i < 7 {
			week += n
		}
		month += n
	}
	return bson.M{"ready": ready, "generatedAtIso": s.GeneratedAt, "activeProfiles": active, "genders": s.Genders, "registrations7Days": week, "registrations30Days": month}
}

func AdminStatistics(ctx context.Context, db *mongo.Database) (bson.M, int64, int64, error) {
	var snapshot globalStatistics
	err := db.Collection("adminStats").FindOne(ctx, bson.M{"statsKey": "global"}, options.FindOne().SetProjection(bson.M{"generatedAtIso": 1, "activeProfileGenders": 1, "dailyActivity": 1})).Decode(&snapshot)
	if err != nil && err != mongo.ErrNoDocuments {
		return nil, 0, 0, err
	}
	unresolved := bson.M{"resolvedAtIso": bson.M{"$in": bson.A{nil, ""}}}
	reports, err := db.Collection("userReports").CountDocuments(ctx, unresolved)
	if err != nil {
		return nil, 0, 0, err
	}
	feedback, err := db.Collection("userFeedback").CountDocuments(ctx, unresolved)
	if err != nil {
		return nil, 0, 0, err
	}
	return snapshot.summary(time.Now().UTC()), reports, feedback, nil
}
