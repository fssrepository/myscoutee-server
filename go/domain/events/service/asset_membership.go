package service

import (
	"context"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
)

func assetMemberSnapshot(current bson.M) bson.M {
	return bson.M{"_id": current["_id"], "updatedDate": current["updatedDate"], "role": current["role"], "status": current["status"]}
}

func PromoteAssetMember(ctx context.Context, db *mongo.Database, current bson.M, asset, target, actor, now string) (bson.M, error) {
	members := db.Collection("activityMembers")
	member := bson.M{"ownerType": "asset", "ownerId": asset, "userId": target, "role": "Manager", "status": "accepted", "managerGrantedByUserId": actor, "actionAtIso": now, "updatedDate": now, "updatedUser": actor}
	if current == nil {
		member["syncKey"] = util.UUID()
		member["createdDate"], member["createdUser"] = now, actor
		if _, err := members.InsertOne(ctx, member); err != nil {
			if mongo.IsDuplicateKeyError(err) {
				return nil, nil
			}
			return nil, err
		}
	} else {
		update := bson.M{"$set": member, "$unset": bson.M{"pendingSource": "", "requestKind": "", "invitedByUserId": ""}}
		result, err := members.UpdateOne(ctx, assetMemberSnapshot(current), update)
		if err != nil || result.MatchedCount == 0 {
			return nil, err
		}
	}
	return member, nil
}
func DeleteAssetMember(ctx context.Context, db *mongo.Database, current bson.M) (bool, error) {
	filter := assetMemberSnapshot(current)
	filter["managerGrantedByUserId"] = current["managerGrantedByUserId"]
	result, err := db.Collection("activityMembers").DeleteOne(ctx, filter)
	return err == nil && result.DeletedCount == 1, err
}
