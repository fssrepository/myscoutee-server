package service

import (
	"cmp"
	"context"
	"regexp"
	"slices"
	"strings"
	"time"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	access "github.com/fssrepository/myscoutee-server/go/domain/access/security"
	"github.com/fssrepository/myscoutee-server/go/domain/events/dto"
)

func memberID(m bson.M) string {
	if oid, ok := m["_id"].(bson.ObjectID); ok {
		return oid.Hex()
	}
	return memberText(m, "_id")
}

func memberAccess(ctx context.Context, db *mongo.Database, user bson.M, id, event, stage string, sync bool) (bool, error) {
	ok, err := access.EventMemberAllowed(ctx, db, "event.member.view", id, user)
	if ok || err != nil || sync || event == "" || stage == "" || !strings.HasPrefix(id, "random-room:"+event+":"+stage+":") {
		return ok, err
	}
	room, err := memberResource(ctx, db, "event", id)
	if err != nil || room["eventType"] != "random-room" && room["eventType"] != "tournament-room" {
		return false, err
	}
	return access.EventMemberAllowed(ctx, db, "event.member.view", event, user)
}

func memberRequest(m bson.M, state string) (any, any, string) {
	switch state {
	case "accepted":
		return nil, nil, "Recently Active"
	case "disqualified":
		return nil, nil, "Disqualified from this event."
	case "pending":
		source := "admin"
		if memberText(m, "pendingSource") == "member" {
			source = "member"
		}
		kind := memberText(m, "requestKind")
		if !slices.Contains([]string{"payment", "join", "invite", "approval", "waitlist", "waitlist-invite"}, kind) {
			kind = "invite"
			if source == "member" {
				kind = "join"
			}
		}
		label := "Invitation pending."
		switch {
		case kind == "payment":
			label = "Waiting for payment."
		case kind == "waitlist":
			label = "Waiting for a spot."
		case kind == "waitlist-invite":
		case kind == "approval" || kind == "join" || source == "member":
			label = "Waiting for admin approval."
			if m["ownerType"] == "asset" {
				label = "Waiting for owner approval."
			}
		}
		return source, kind, label
	}
	return nil, nil, "Invitation pending."
}

func involved(ctx context.Context, db *mongo.Database, kind, id string, ids []string, current []bson.M, resource bson.M, managers map[string]bool, now string) (map[string][]bson.M, error) {
	branches := bson.A{bson.M{"ownerType": kind, "ownerId": id}}
	if kind != "asset" {
		branches = append(branches, bson.M{"ownerId": bson.M{"$regex": "^" + regexp.QuoteMeta(id) + ":"}})
	}
	rows, err := store.Find[bson.M](ctx, db.Collection("activityMembers"), bson.M{"userId": bson.M{"$in": ids}, "status": bson.M{"$nin": bson.A{"deleted", "suppressed", "removed"}}, "$or": branches},
		options.Find().SetProjection(bson.M{"userId": 1, "ownerId": 1, "ownerType": 1, "metWhere": 1, "role": 1, "status": 1, "actionAtIso": 1}))
	if err != nil {
		return nil, err
	}
	rows = append(rows, current...)
	key := func(m bson.M) string { return memberText(m, "ownerType") + ":" + memberText(m, "ownerId") }
	slices.SortStableFunc(rows, func(a, b bson.M) int {
		if n := cmp.Compare(util.SortableDate(memberText(a, "actionAtIso")), util.SortableDate(memberText(b, "actionAtIso"))); n != 0 {
			return n
		}
		return strings.Compare(key(a), key(b))
	})
	labels := map[string]string{"event": "Event", "subEvent": "Sub event", "group": "Group", "asset": "Asset"}
	result := map[string][]bson.M{}
	seen := map[[2]string]bool{}
	for _, row := range rows {
		uid, k, owner := memberText(row, "userId"), memberText(row, "ownerType"), memberText(row, "ownerId")
		pair := [2]string{uid, key(row)}
		if labels[k] == "" || owner == "" || seen[pair] {
			continue
		}
		seen[pair] = true
		label := cmp.Or(memberText(row, "metWhere"), labels[k])
		if _, tail, ok := strings.Cut(owner, ":slot:"); ok {
			if _, date, found := strings.Cut(tail, ":"); found {
				tail = date
			}
			if instant := util.ParseExactInstant(tail); instant != nil {
				label += " · " + instant.UTC().Format("Jan 2")
			}
		}
		status := memberStatus(row)
		role := roleOf(row, resource, managers)
		detail := labels[k] + " · " + strings.ToUpper(status[:1]) + status[1:] + " · " + role
		result[uid] = append(result[uid], bson.M{"id": pair[1], "ownerType": k, "ownerId": owner, "label": label, "detail": detail, "status": status, "role": role, "actionAtIso": cmp.Or(memberText(row, "actionAtIso"), now)})
	}
	return result, nil
}

func ActivityRoster(ctx context.Context, db *mongo.Database, user bson.M, q dto.MembersRequest, pending, sync bool, card func(bson.M) bson.M) ([]bson.M, int) {
	kind, id := strings.TrimSpace(q.Owner.Kind), strings.TrimSpace(q.Owner.ID)
	event, stage, request := strings.TrimSpace(q.EventID), strings.TrimSpace(q.SubEventID), strings.TrimSpace(q.AssetRequestID)
	if !sync && strings.EqualFold(kind, "event") || sync && kind == "event" && id != "" {
		ok, err := memberAccess(ctx, db, user, id, event, stage, sync)
		if err != nil {
			return nil, 503
		}
		if !ok {
			return nil, 403
		}
	}
	if id == "" || !slices.Contains([]string{"event", "subEvent", "group", "asset"}, kind) {
		return []bson.M{}, 200
	}
	scoped := kind == "asset" && event != "" && stage != ""
	if request != "" && !scoped {
		return []bson.M{}, 200
	}
	filter := bson.M{"ownerType": kind, "ownerId": id}
	if pending && !scoped {
		filter["status"] = "pending"
	}
	rows, err := store.Find[bson.M](ctx, db.Collection("activityMembers"), filter)
	if err != nil {
		return nil, 503
	}
	if scoped {
		rows, err = scopedAssetMembers(ctx, db, id, event, stage, request, pending, rows)
		if err != nil {
			return nil, 503
		}
	}
	rows = slices.DeleteFunc(rows, func(row bson.M) bool {
		return memberText(row, "userId") == "" || slices.Contains([]string{"deleted", "removed", "suppressed"}, memberStatus(row))
	})
	if len(rows) == 0 {
		return []bson.M{}, 200
	}
	resource, err := memberResource(ctx, db, kind, id)
	if err != nil {
		return nil, 503
	}
	managers, err := eventManagers(ctx, db, kind, id, rows)
	if err != nil {
		return nil, 503
	}
	priority := func(row bson.M) int {
		switch memberStatus(row) {
		case "disqualified":
			return 3
		case "I":
			return 4
		}
		return memberPriority(row, resource, managers)
	}
	slices.SortStableFunc(rows, func(a, b bson.M) int {
		if n := cmp.Compare(priority(a), priority(b)); n != 0 {
			return n
		}
		if n := strings.Compare(memberText(b, "actionAtIso"), memberText(a, "actionAtIso")); n != 0 {
			return n
		}
		return strings.Compare(memberText(a, "userId"), memberText(b, "userId"))
	})
	ids := []string{}
	for _, m := range rows {
		ids = append(ids, memberText(m, "userId"))
	}
	ids = util.DistinctIDs(ids)
	now := util.ISO(time.Now())
	history, err := involved(ctx, db, kind, id, ids, rows, resource, managers, now)
	if err != nil {
		return nil, 503
	}
	users, err := store.Find[bson.M](ctx, db.Collection("users"), bson.M{"userId": bson.M{"$in": ids}})
	if err != nil {
		return nil, 503
	}
	profiles := map[string]bson.M{}
	cards := map[string]bson.M{}
	for _, u := range users {
		uid := memberText(u, "userId")
		profiles[uid] = u
		cards[uid] = card(u)
	}
	result := []bson.M{}
	viewer := memberText(user, "userId")
	for _, m := range rows {
		uid := memberText(m, "userId")
		u := profiles[uid]
		name, initials := memberText(u, "name"), memberText(u, "initials")
		if u == nil {
			name = uid
			initials = util.Initials(uid)
		}
		gender, avatar := "man", ""
		if memberText(u, "gender") == "woman" {
			gender = "woman"
		}
		if images := accounts.ProfileStrings(u["images"]); len(images) > 0 {
			avatar = images[0]
		}
		status, role := memberStatus(m), roleOf(m, resource, managers)
		source, requestKind, label := memberRequest(m, status)
		invited := memberText(m, "invitedByUserId")
		action := cmp.Or(memberText(m, "actionAtIso"), now)
		entry := bson.M{"id": cmp.Or(memberText(m, "syncKey"), memberID(m)), "userId": uid, "name": name, "initials": initials, "gender": gender, "city": memberText(u, "city"), "statusText": label,
			"role": role, "status": status, "pendingSource": source, "requestKind": requestKind, "invitedByUserId": invited, "invitedByActiveUser": viewer != "" && viewer == invited, "metAtIso": cmp.Or(memberText(m, "metAtIso"), action), "actionAtIso": action, "metWhere": memberText(m, "metWhere"), "avatarUrl": avatar, "profile": cards[uid], "involvements": history[uid], "revision": cmp.Or(memberText(m, "updatedDate"), memberText(m, "actionAtIso"), memberID(m)), "organizerOnly": m["organizerOnly"] == true, "votingEligible": false}
		for _, k := range []string{"attendanceStatus", "checkedInAtIso", "checkedInByUserId", "checkedInTicketId", "managerGrantedByUserId"} {
			entry[k] = nil
			if value := memberText(m, k); value != "" && (k != "managerGrantedByUserId" || role == "Manager") {
				entry[k] = value
			}
		}
		result = append(result, entry)
	}
	return result, 200
}
