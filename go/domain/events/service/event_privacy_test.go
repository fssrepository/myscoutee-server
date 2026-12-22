package service

import (
	"maps"
	"reflect"
	"testing"

	"go.mongodb.org/mongo-driver/v2/bson"
)

func TestCleanResourcesPreservesOtherMembersAndCanBeRepeated(t *testing.T) {
	row := bson.M{
		"supplyContributionEntriesByAssetId": bson.M{
			"shared": bson.A{bson.M{"userId": "deleted"}, bson.M{"userId": "other", "quantity": 3}},
			"only":   bson.A{bson.M{"userId": "deleted"}},
		},
		"assetSettingsByType": bson.M{"car": bson.M{
			"mine":   bson.M{"addedByUserId": "deleted"},
			"theirs": bson.M{"addedByUserId": "other", "seats": 4},
		}},
		"assetAssignmentIds": bson.M{"car": bson.A{"mine", "theirs"}},
		"ownerId":            "shared-event",
	}
	want := bson.M{
		"supplyContributionEntriesByAssetId": bson.M{"shared": bson.A{bson.M{"userId": "other", "quantity": 3}}},
		"assetSettingsByType":                bson.M{"car": bson.M{"theirs": bson.M{"addedByUserId": "other", "seats": 4}}},
		"assetAssignmentIds":                 bson.M{"car": bson.A{"theirs"}},
	}
	changes := cleanResources(row, "deleted", []string{"mine"})
	if !reflect.DeepEqual(changes, want) {
		t.Fatalf("cleanup = %v, want %v", changes, want)
	}
	maps.Copy(row, changes)
	if again := cleanResources(row, "deleted", []string{"mine"}); len(again) != 0 {
		t.Fatalf("repeat cleanup changed resources: %v", again)
	}
}
