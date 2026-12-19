package service

import (
	"cmp"
	"context"
	"errors"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/mapper"
)

// Persist the prior visibility, new status and pending support message together.
func ModerateProfile(ctx context.Context, a accounts.Accounts, u bson.M, block bool, notice bson.M, observer *accounts.StatusObserver) (bool, int) {
	current := mapper.Text(u, "profileStatus")
	if block == (current == "blocked") {
		return false, 200
	}
	match := bson.M{"_id": u["_id"], "workspaceGroupId": u["workspaceGroupId"], "profileStatus": u["profileStatus"]}
	fields := bson.M{"profileStatusWork": util.UUID()}
	update := bson.M{"$set": fields}
	if block {
		fields["profileStatus"] = "blocked"
		fields["previousProfileStatus"] = cmp.Or(current, "public")
		if notice != nil {
			if pending, _ := u["profileSupportWork"].(bson.A); len(pending) >= 100 {
				return false, 503
			}
			notice["id"] = "profile-block:" + util.UUID()
			if u["profileSupportWork"] == nil {
				match["profileSupportWork"] = nil
				fields["profileSupportWork"] = bson.A{notice}
			} else {
				match["profileSupportWork.99"] = bson.M{"$exists": false}
				update["$push"] = bson.M{"profileSupportWork": notice}
			}
		}
	} else {
		previous := mapper.Text(u, "previousProfileStatus")
		if previous == "" || previous == "blocked" {
			previous = "public"
		}
		fields["profileStatus"] = previous
		update["$unset"] = bson.M{"previousProfileStatus": 1}
	}
	var saved bson.M
	err := a.DB.Collection("users").FindOneAndUpdate(ctx, match, update, options.FindOneAndUpdate().SetReturnDocument(options.After)).Decode(&saved)
	if errors.Is(err, mongo.ErrNoDocuments) {
		return false, 409
	}
	if err != nil {
		return false, 503
	}
	accounts.DeliverStatus(ctx, a.DB, a.Demo, saved, observer)
	return true, 200
}
