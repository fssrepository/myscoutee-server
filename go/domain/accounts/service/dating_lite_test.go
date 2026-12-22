package service

import (
	"testing"

	"go.mongodb.org/mongo-driver/v2/bson"

	base "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-server/go/domain/accounts/dto"
)

func TestDatingProfileModeAndVisibility(t *testing.T) {
	for _, tc := range []struct{ status, visibility string }{
		{"A", "public"}, {"F", "friends only"}, {"H", "host only"}, {"I", "inactive"},
	} {
		t.Run(tc.visibility, func(t *testing.T) {
			user := bson.M{"userId": "actor", "status": tc.status}
			p := base.Principal{User: user}
			for _, mode := range []string{"", "advanced", "lite"} {
				if mode != "" {
					user["interfaceMode"] = mode
				}
				want := "lite"
				if mode == "advanced" {
					want = mode
				}
				profile := p.Profile("actor")
				if profile["interfaceMode"] != want || profile["profileStatus"] != tc.visibility {
					t.Errorf("mode %q, got %v / %v", mode, profile["interfaceMode"], profile["profileStatus"])
				}
			}
		})
	}
}

func TestDatingMenuCountsEventChatsAndContactRequestsOnlyOnTheirOwnButtons(t *testing.T) {
	for _, mode := range []string{"lite", "advanced"} {
		user := bson.M{"interfaceMode": mode, "profileStatus": "friends only", "contactRequestsPending": 3,
			"activities": bson.M{"chats": 4, "chat": bson.M{"event": 4}, "contacts": 6, "notifications": 8}}
		menu := menuCounters(user, user, activities(user))
		if menu["contactRequestsPending"] != 3 || doc(menu["chat"])["event"] != 4 || doc(menu["menuCounters"])["datingAdvanced"] != 0 {
			t.Errorf("%s counters = %v", mode, menu)
		}
		a := doc(user["activities"])
		a["chats"] = 6
		a["event"] = bson.M{"all": 3, "active": 3}
		a["feedbackCounts"] = bson.M{"pending": 1, "ownEvents": 2, "feedbacked": 5}
		menu = menuCounters(user, user, activities(user))
		if got := doc(menu["menuCounters"])["datingAdvanced"]; got != 8 {
			t.Errorf("%s advanced = %v, want 2 other chats + 3 events + 3 feedback", mode, got)
		}
	}
}

func TestDatingFiltersUseSavedDetailsAndInclusiveLimits(t *testing.T) {
	user := bson.M{"age": int32(30), "height": "175 cm", "gender": "man", "languages": bson.A{"English", "Hungarian"},
		"profileDetails": bson.A{bson.M{"rows": bson.A{bson.M{"labelKey": "profile.gender", "value": "woman"}, bson.M{"labelKey": "profile.details.interest", "value": "Travel, Music"}, bson.M{"labelKey": "profile.details.pets", "value": "Cat"}}}}}
	for _, tc := range []struct {
		name   string
		filter dto.UserGameFilterPreferences
		want   bool
	}{
		{"inclusive", dto.UserGameFilterPreferences{AgeMin: new(int32(30)), HeightMaxCm: new(int32(175)), Languages: []string{"hungarian"}, Interests: []string{"music"}, Genders: []string{"woman"}}, true},
		{"age", dto.UserGameFilterPreferences{AgeMax: new(int32(29))}, false},
		{"height", dto.UserGameFilterPreferences{HeightMinCm: new(int32(176))}, false},
		{"stored gender takes priority", dto.UserGameFilterPreferences{Genders: []string{"man"}}, false},
		{"pet mismatch", dto.UserGameFilterPreferences{Pets: []string{"dog"}}, false},
		{"missing detail", dto.UserGameFilterPreferences{Smoking: []string{"never"}}, false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			if got := matchesGameFilters(user, &tc.filter); got != tc.want {
				t.Fatalf("match = %t, want %t", got, tc.want)
			}
		})
	}
}
