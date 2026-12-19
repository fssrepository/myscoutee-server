package mapper

import (
	"slices"
	"strings"

	"go.mongodb.org/mongo-driver/v2/bson"

	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	base "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	groups "github.com/fssrepository/myscoutee-server/go/domain/groups/api"
)

func doc(v any) bson.M { d, _ := v.(bson.M); return d }
func Attention(u bson.M) int {
	a := doc(u["activities"])
	n := base.Count
	score := n(a["game"]) + n(a["feedback"])
	tier, _ := u["hostTier"].(string)
	if strings.EqualFold(strings.TrimSpace(tier), "Admin") {
		support := doc(doc(a["chat"])["supportCases"])
		return score + n(a["adminJobs"]) + n(a["adminMetrics"]) + n(support["pending"]) + n(support["warned"]) + n(support["picked"]) + n(support["blocked"])
	}
	for _, part := range []string{"host", "member"} {
		if n(doc(doc(u["impressions"])[part])["unreadCount"]) > 0 {
			score++
		}
	}
	return score + n(u["paymentRefundsPending"]) + n(a["chats"]) + n(doc(a["event"])["all"])
}

// WorkspaceProfile copies only the personal fields allowed by group admission.
func WorkspaceProfile(account bson.M, id string) bson.M {
	user := bson.M{
		"userId": "group-" + util.UUID(), "syncKey": util.UUID(), "workspaceGroupId": id, "accountUserId": account["userId"],
		"interfaceMode": "lite", "operator": false, "menuCounters": bson.M{}, "menuCounterVersions": bson.M{},
		"images": bson.A{}, "languages": bson.A{}, "profileDetails": bson.A{}, "devices": bson.A{},
		"feedbackCounterReceipts": bson.M{}, "profileSupportWork": bson.A{},
		"paymentSpentTotals": bson.M{}, "paymentIncomeTotals": bson.M{}, "paymentAllTotals": bson.M{},
		"cashReceiptReversals": bson.A{}, "contactPermissionCounterVersions": bson.M{}, "contactPermissionContactVersions": bson.M{},
	}
	for _, field := range strings.Fields("name initials age birthday gender city height physique languages horoscope headline about images locationCoordinates partitionKey profileDetails profileStatus status statusText completion profileFormVersion") {
		if v := account[field]; v != nil {
			user[field] = v
		}
	}
	tier, _ := account["hostTier"].(string)
	status, _ := user["statusText"].(string)
	if slices.Contains(groups.BaseIDs, id) && strings.EqualFold(tier, "Admin") {
		user["hostTier"] = "Admin"
	} else if strings.EqualFold(status, "admin workspace") {
		user["statusText"] = ""
	}
	return user
}
