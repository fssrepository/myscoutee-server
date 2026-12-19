package service

import "go.mongodb.org/mongo-driver/v2/bson"

func issueVIP(next, current bson.M, organizer bool, pricing any, now string) {
	if current["eventVipOfferedAtIso"] == now {
		return
	}
	next["eventVipInvitation"], next["eventVipAcceptedAtIso"] = organizer, nil
	next["eventVipOfferedAtIso"], next["eventVipOfferedPricing"] = nil, nil
	if !organizer {
		return
	}
	next["eventVipOfferedAtIso"], next["eventVipOfferedPricing"] = now, pricing
	priceAudit(next, current, "offered", next["invitedByUserId"], now, pricing)
}

func acceptVIP(next, current bson.M, pricing any, now string) {
	if current["eventVipInvitation"] == true && memberText(current, "eventVipAcceptedAtIso") == "" {
		next["eventVipAcceptedAtIso"] = now
		next["eventVipOfferedAtIso"] = current["eventVipOfferedAtIso"]
		priceAudit(next, current, "accepted", next["userId"], now, pricing)
	}
}
func priceAudit(next, current bson.M, action string, actor any, now string, pricing any) {
	id := memberText(next, "ownerId") + ":" + memberText(next, "userId") + ":" + memberText(next, "eventVipOfferedAtIso")
	entries, _ := current["eventVipPriceAudit"].(bson.A)
	for _, v := range entries {
		entry, _ := v.(bson.M)
		if entry["invitationId"] == id && entry["action"] == action {
			return
		}
	}
	next["eventVipPriceAudit"] = append(entries, bson.M{"invitationId": id, "action": action, "actorUserId": actor, "atIso": now, "pricing": pricing})
}
