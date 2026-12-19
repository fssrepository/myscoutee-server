package service

import (
	"context"
	"errors"
	"time"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"github.com/fssrepository/myscoutee-base/server/go/domain/accounts/document"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/mapper"
	"github.com/fssrepository/myscoutee-server/go/domain/accounts/api"
)

func AccountInactivity(observer *accounts.StatusObserver) api.AccountInactivity {
	return func(ctx context.Context, db *mongo.Database, demo bool, uid string, days int, now time.Time) (api.InactivityOutcome, error) {
		result := api.InactivityOutcome{Status: "skipped", DetailKey: "missing"}
		if uid == "" {
			return result, nil
		}
		users := db.Collection("users")
		var u bson.M
		err := users.FindOne(ctx, bson.M{"userId": uid}, options.FindOne().SetProjection(bson.M{"userId": 1, "email": 1, "status": 1, "profileStatus": 1, "devices": 1})).Decode(&u)
		if errors.Is(err, mongo.ErrNoDocuments) || u["status"] == "D" || u["profileStatus"] == "deleted" {
			return result, nil
		}
		if err != nil {
			return result, err
		}
		result.Profile = u
		var latest *time.Time
		devices, _ := u["devices"].(bson.A)
		for _, raw := range devices {
			device, _ := raw.(bson.M)
			for _, key := range []string{"lastSeenAtIso", "lastRegisteredAtIso"} {
				latest = util.MaxInstant(latest, util.ParseInstant(mapper.Text(device, key)))
			}
		}
		// An older session cannot extend this deadline. Include the boundary day for time zones.
		threshold := now.UTC().AddDate(0, 0, -days)
		cutoff := threshold
		if latest != nil && latest.After(cutoff) {
			cutoff = *latest
		}
		filter := bson.M{"userId": uid, "createdDate": bson.M{"$gte": cutoff.AddDate(0, 0, -1).Format(time.DateOnly)}}
		actions, err := db.Collection(document.UserSessionActionCollection).Find(ctx, filter, options.Find().SetProjection(bson.M{"_id": 0, "createdDate": 1}))
		if err != nil {
			return result, err
		}
		defer actions.Close(ctx)
		for actions.Next(ctx) {
			date, _ := actions.Current.Lookup("createdDate").StringValueOK()
			latest = util.MaxInstant(latest, util.ParseInstant(date))
		}
		if err := actions.Err(); err != nil {
			return result, err
		}
		if latest != nil && latest.After(threshold) {
			due := latest.AddDate(0, 0, days)
			result.Status, result.DetailKey, result.NextDue = "scheduled", "active", &due
			return result, nil
		}
		if u["profileStatus"] == "inactive" || u["status"] == "I" {
			result.DetailKey = "inactive"
			return result, nil
		}
		match := bson.M{"userId": uid, "profileStatus": u["profileStatus"], "status": u["status"]}
		fields := bson.M{"profileStatus": "inactive", "status": "I", "profileStatusWork": util.UUID()}
		var saved bson.M
		if err := users.FindOneAndUpdate(ctx, match, bson.M{"$set": fields}, options.FindOneAndUpdate().SetReturnDocument(options.After)).Decode(&saved); err != nil {
			return result, err
		}
		accounts.DeliverStatus(ctx, db, demo, saved, observer)
		result.Status, result.DetailKey = "completed", "deactivated"
		return result, nil
	}
}
