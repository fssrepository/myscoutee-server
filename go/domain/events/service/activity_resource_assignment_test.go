package service

import (
	"go.mongodb.org/mongo-driver/v2/bson"
	"testing"
)

func TestRetainedResourceIdentities(t *testing.T) {
	state := func(manager, user string) bson.M {
		return bson.M{
			"assetOwnerUserId":                   "owner",
			"assetAssignmentIds":                 bson.M{"Supplies": bson.A{"asset"}},
			"assetSettingsByType":                bson.M{"Supplies": bson.M{"asset": bson.M{"addedByUserId": manager}}},
			"supplyContributionEntriesByAssetId": bson.M{"asset": bson.A{bson.M{"_id": "entry", "userId": user, "quantity": 2}}},
		}
	}
	stored := state("manager", "contributor")
	before := resourceMap(stored, "assetAssignmentIds")
	if _, ok := assignmentRemovals(state("other", "contributor"), before, stored); ok {
		t.Fatal("replacement changed the manager")
	}
	if _, ok := supplyChanges(stored, state("manager", "other")); ok {
		t.Fatal("replacement changed the contributor")
	}
	if notices, ok := supplyChanges(stored, state("manager", "contributor")); !ok || len(notices) != 0 {
		t.Fatal("unchanged contribution triggered a notification")
	}
}
