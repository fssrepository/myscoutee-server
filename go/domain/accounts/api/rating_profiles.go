package api

import (
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"strings"
)

func ActivityRateVisible(u bson.M) bool {
	field := func(key string) string { s, _ := u[key].(string); return strings.TrimSpace(s) }
	if field("userId") == "" || u["operator"] == true {
		return false
	}
	switch accounts.ProfileStatus(field("status"), field("profileStatus")) {
	case "blocked", "inactive", "deleted", "onboarding":
		return false
	}
	return field("name") != "" || u["age"] != nil || u["locationCoordinates"] != nil || len(accounts.ProfileStrings(u["images"])) > 0
}
