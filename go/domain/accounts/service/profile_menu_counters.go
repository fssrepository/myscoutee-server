package service

import (
	"strings"

	"go.mongodb.org/mongo-driver/v2/bson"

	base "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
)

func activities(u bson.M) bson.M {
	a := doc(u["activities"])
	out := base.Counters(a, "game chats invitations events hosting cars accommodation supplies tickets contacts feedback adminJobs adminMetrics notifications")
	out["chat"] = base.Counters(doc(a["chat"]), "all event subEvent group service appSupport groupSupport contacts campaign cases")
	out["event"] = base.Counters(doc(a["event"]), "all active pending invitations hosting drafts trash watchlist")
	out["asset"] = base.Counters(doc(a["asset"]), "cars accommodation supplies tickets carsPending accommodationPending suppliesPending")
	out["feedbackCounts"] = base.Counters(doc(a["feedbackCounts"]), "ownEvents pending feedbacked removed")
	doc(out["chat"])["supportCases"] = base.Counters(doc(doc(a["chat"])["supportCases"]), "pending warned picked solved blocked all")
	out["paymentRefundsPending"] = base.Count(u["paymentRefundsPending"])
	out["contactRequestsPending"] = base.Count(u["contactRequestsPending"])
	return out
}

func moduleCounters(u, account, menu bson.M) bson.M {
	values := bson.M{}
	if u == nil {
		return values
	}
	for _, profile := range []bson.M{account, u} {
		for k, v := range doc(profile["menuCounters"]) {
			values[k] = base.Count(v)
		}
	}
	n := base.Count
	advanced := n(values["groups_hosting"]) + n(values["groups_participation"]) + n(doc(u["following"])["eventCount"])
	for _, v := range doc(doc(u["feedCounters"])["counts"]) {
		advanced += n(v)
	}
	for _, k := range strings.Fields("paymentRefundsPending game cars accommodation supplies tickets") {
		advanced += n(menu[k])
	}
	advanced += max(0, n(menu["chats"])-n(doc(menu["chat"])["event"])) + n(doc(menu["event"])["all"])
	if doc(u["activities"])["feedbackCounts"] == nil {
		advanced += n(menu["feedback"])
	} else {
		f := doc(menu["feedbackCounts"])
		advanced += n(f["pending"]) + n(f["ownEvents"])
	}
	values["datingAdvanced"] = min(2147483647, advanced)
	return values
}

// Chat headers only expose the chat counters from the selected profile.
func ChatCounters(u bson.M) bson.M { return activities(u) }
