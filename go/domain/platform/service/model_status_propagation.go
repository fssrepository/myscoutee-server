package service

import (
	"cmp"
	"context"
	"maps"
	"slices"
	"strings"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	notify "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/api"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	"github.com/fssrepository/myscoutee-server/go/common/delivery/lifecycle"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

type ModelStatus struct {
	Outbox jobs.Outbox
	Labels map[string]string
}
type StatusTargets struct {
	Events, Assets map[string]*StatusDependent
	Conflict       bool
}
type StatusDependent struct {
	Actor        string
	Group        *string
	space, owner string
	admin        bool
}

func (o *StatusTargets) link(kind, id, actor string, admin bool) *StatusDependent {
	items := o.Events
	if kind == "asset" {
		items = o.Assets
	}
	v := items[id]
	if v == nil {
		v = &StatusDependent{Actor: actor}
		items[id] = v
	}
	v.admin = v.admin || admin
	return v
}

// Resolve each shared workspace once. Older records inherit the owner's workspace.
func (s ModelStatus) route(ctx context.Context, o StatusTargets) error {
	var targets []*StatusDependent
	var owners, spaces []string
	for _, items := range []map[string]*StatusDependent{o.Events, o.Assets} {
		for _, v := range items {
			targets = append(targets, v)
			if v.space == "" && v.owner != "" {
				owners = append(owners, v.owner)
			}
		}
	}
	if len(owners) > 0 {
		rows, err := store.Find[bson.M](ctx, s.Outbox.DB.Collection("users"), bson.M{"userId": bson.M{"$in": util.DistinctIDs(owners)}}, options.Find().SetProjection(bson.M{"userId": 1, "workspaceGroupId": 1}))
		if err != nil {
			return err
		}
		work := map[string]string{}
		for _, r := range rows {
			work[statusText(r, "userId")] = statusText(r, "workspaceGroupId")
		}
		for _, v := range targets {
			if v.space == "" {
				v.space = work[v.owner]
			}
		}
	}
	for _, v := range targets {
		spaces = append(spaces, v.space)
	}
	spaces = util.DistinctIDs(spaces)
	if len(spaces) == 0 {
		return nil
	}
	groups, err := s.Outbox.Routing.Workspaces(ctx, s.Outbox.DB, spaces)
	if err != nil {
		return err
	}
	for _, v := range targets {
		if id := groups[v.space].BaseID; id != "" {
			v.Group = &id
		}
	}
	return nil
}

type responsibility struct {
	admins, members []string
	accepted        int
}

func statusText(r bson.M, k string) string { s, _ := r[k].(string); return strings.TrimSpace(s) }
func suppressed(r bson.M) string {
	p, s := statusText(r, "profileStatus"), strings.ToUpper(statusText(r, "status"))
	switch {
	case p == "deleted" || s == "D":
		return "D"
	case p == "blocked" || s == "B":
		return "B"
	case p == "inactive" || s == "I":
		return "I"
	}
	return ""
}
func adminRole(kind, role string) bool {
	return role == "Admin" || kind == "asset" && role == "Manager"
}
func (s ModelStatus) Apply(ctx context.Context, ids []string) (StatusTargets, error) {
	result := StatusTargets{Events: map[string]*StatusDependent{}, Assets: map[string]*StatusDependent{}}
	if len(ids) == 0 {
		return result, nil
	}
	members, err := store.Find[bson.M](ctx, s.Outbox.DB.Collection("activityMembers"), bson.M{"userId": bson.M{"$in": ids}, "status": "accepted", "ownerType": bson.M{"$in": bson.A{"event", "asset"}}}, options.Find().SetProjection(bson.M{"ownerType": 1, "ownerId": 1, "userId": 1, "role": 1}))
	if err != nil {
		return result, err
	}
	for _, p := range members {
		kind, id := statusText(p, "ownerType"), statusText(p, "ownerId")
		admin := adminRole(kind, statusText(p, "role"))
		if id != "" && (kind == "event" || admin) {
			result.link(kind, id, statusText(p, "userId"), admin)
		}
	}
	managed := map[string][]string{"event": slices.Collect(maps.Keys(result.Events)), "asset": slices.Collect(maps.Keys(result.Assets))}
	for _, kind := range []string{"event", "asset"} {
		if err = s.applyOwned(ctx, kind, ids, managed[kind], &result); err != nil {
			return result, err
		}
	}
	err = s.route(ctx, result)
	return result, err
}

func adminIDs(r bson.M) []string {
	ids := []string{statusText(r, "creatorUserId")}
	items, _ := r["admins"].(bson.A)
	for _, v := range items {
		if uid, ok := v.(string); ok {
			ids = append(ids, uid)
		}
	}
	return util.DistinctIDs(ids)
}
func ongoing(row bson.M) bool {
	for _, key := range []string{"endAtIso", "startAtIso"} {
		if t, err := time.Parse(time.RFC3339Nano, statusText(row, key)); err == nil {
			return !t.Before(time.Now())
		}
	}
	return true
}

func (s ModelStatus) applyOwned(ctx context.Context, kind string, ids, managed []string, out *StatusTargets) error {
	db := s.Outbox.DB
	key, owner := "sourceId", "creatorUserId"
	if kind == "asset" {
		key, owner = "assetId", "ownerUserId"
	}
	in := bson.M{"$in": ids}
	cases := bson.A{bson.M{owner: in}}
	if kind == "event" {
		cases = append(cases, bson.M{"admins": in})
	}
	if len(managed) > 0 {
		cases = append(cases, bson.M{key: bson.M{"$in": managed}})
	}
	projection := bson.M{key: 1, owner: 1, "workspaceGroupId": 1, "updatedDate": 1, "updatedUser": 1, "version": 1, "status": 1, "statusBeforeSuppression": 1, "moderationStatus": 1, "title": 1, "imageUrl": 1}
	if kind == "event" {
		for _, k := range []string{"admins", "startAtIso", "endAtIso", "capacityTotal", "acceptedMembers"} {
			projection[k] = 1
		}
	} else {
		projection["ownerReleasedAtIso"] = 1
		projection["requests.userId"] = 1
	}
	rows, err := store.Find[bson.M](ctx, db.Collection(kind+"s"), bson.M{"$or": cases}, options.Find().SetProjection(projection))
	if err != nil || len(rows) == 0 {
		return err
	}
	roles := map[string]*responsibility{}
	var objects []string
	var responsible []string
	for _, r := range rows {
		id := statusText(r, key)
		if id == "" {
			continue
		}
		uid := statusText(r, owner)
		actor := ""
		if slices.Contains(ids, uid) {
			actor = uid
		} else if kind == "event" && ongoing(r) {
			for _, admin := range adminIDs(r) {
				if slices.Contains(ids, admin) {
					actor = admin
					break
				}
			}
		}
		var dependency *StatusDependent
		if actor != "" {
			dependency = out.link(kind, id, actor, true)
		} else if kind == "event" {
			dependency = out.Events[id]
		} else {
			dependency = out.Assets[id]
		}
		if dependency == nil {
			continue
		}
		dependency.space, dependency.owner = statusText(r, "workspaceGroupId"), uid
		if !dependency.admin || kind == "asset" && (statusText(r, "status") == "T" || statusText(r, "ownerReleasedAtIso") != "") {
			continue
		}
		v := roles[id]
		if v == nil {
			objects = append(objects, id)
			v = &responsibility{}
			roles[id] = v
		}
		if kind == "event" {
			v.admins = append(v.admins, adminIDs(r)...)
		} else {
			v.admins = append(v.admins, statusText(r, owner))
		}
	}
	if len(objects) == 0 {
		return nil
	}
	members, err := store.Find[bson.M](ctx, db.Collection("activityMembers"), bson.M{"ownerType": kind, "ownerId": bson.M{"$in": objects}, "status": "accepted"}, options.Find().SetProjection(bson.M{"ownerId": 1, "userId": 1, "role": 1}))
	if err != nil {
		return err
	}
	for _, member := range members {
		v := roles[statusText(member, "ownerId")]
		uid := statusText(member, "userId")
		if v == nil {
			continue
		}
		v.members = append(v.members, uid)
		v.accepted++
		if adminRole(kind, statusText(member, "role")) {
			v.admins = append(v.admins, uid)
		}
	}
	for _, v := range roles {
		v.admins = util.DistinctIDs(v.admins)
		responsible = append(responsible, v.admins...)
	}
	users, err := store.Find[bson.M](ctx, db.Collection("users"), bson.M{"userId": bson.M{"$in": util.DistinctIDs(responsible)}}, options.Find().SetProjection(bson.M{"userId": 1, "status": 1, "profileStatus": 1}))
	if err != nil {
		return err
	}
	statuses := map[string]string{}
	for _, p := range users {
		statuses[statusText(p, "userId")] = suppressed(p)
	}
	for _, r := range rows {
		id := statusText(r, key)
		v := roles[id]
		if v == nil || kind == "event" && !ongoing(r) {
			continue
		}
		if err := s.applyStatus(ctx, kind, id, r, v, statuses, out); err != nil {
			return err
		}
	}
	return nil
}

func (s ModelStatus) applyStatus(ctx context.Context, kind, id string, row bson.M, v *responsibility, statuses map[string]string, out *StatusTargets) error {
	if slices.Contains([]string{"blocked", "rejected", "under-review"}, statusText(row, "moderationStatus")) {
		return nil
	}
	var active []string
	next := ""
	for _, uid := range v.admins {
		switch status := statuses[uid]; status {
		case "D", "B":
			next = status
		case "I":
			if next != "B" {
				next = status
			}
		default:
			active = append(active, uid)
		}
	}
	if next != "" && len(active) > 0 {
		next = "UR"
	}
	current, saved := statusText(row, "status"), statusText(row, "statusBeforeSuppression")
	hidden := current == "UR" || current == "I" || current == "B" || current == "D"
	restore := next == ""
	previous := current
	update := bson.M{"$inc": bson.M{"version": int64(1)}}
	if restore {
		if !hidden || kind == "asset" && len(active) == 0 {
			return nil
		}
		if kind == "event" {
			capacity := lifecycle.Revision(row["capacityTotal"])
			if capacity > 0 && max(lifecycle.Revision(row["acceptedMembers"]), int64(v.accepted)) >= capacity {
				return nil
			}
		}
		next = cmp.Or(saved, "A")
		update["$set"] = bson.M{"status": next}
		update["$unset"] = bson.M{"statusBeforeSuppression": 1}
	} else {
		if current == next && saved != "" {
			return nil
		}
		if hidden {
			previous = saved
		}
		previous = cmp.Or(previous, "A")
		update["$set"] = bson.M{"status": next, "statusBeforeSuppression": previous}
	}
	q := bson.M{"_id": row["_id"], "status": row["status"], "version": row["version"], "moderationStatus": row["moderationStatus"]}
	if id, ok := row["_id"].(string); ok {
		q["_id"] = store.MongoID(id)
	}
	if statusText(row, "updatedDate") != "" {
		q["updatedDate"] = row["updatedDate"]
	}
	// Save the attachment revision and its recipients atomically with the status.
	work := bson.M{"id": util.UUID(), "revision": lifecycle.Revision(row["version"]) + 1,
		"profileStatus": true, "actor": statusText(row, "updatedUser"), "available": restore}
	if kind == "asset" {
		work["counterUsers"] = bson.A{}
		if !restore {
			work["reason"] = next
		}
	} else if !restore {
		work["attachmentReason"] = next
	}
	if notice := s.notice(kind, id, row, next, previous, active, v.members); notice != nil {
		work["notification"] = notice
	}
	q["lifecycleWork.31"] = bson.M{"$exists": false}
	update["$push"] = bson.M{"lifecycleWork": work}
	result, err := s.Outbox.DB.Collection(kind+"s").UpdateOne(ctx, q, update)
	if err != nil {
		return err
	}
	if result.MatchedCount == 0 {
		out.Conflict = true
		return nil
	}
	return nil
}

func (s ModelStatus) notice(kind, id string, row bson.M, next, previous string, active, members []string) *notify.NotificationIntent {
	scope := kind + "-active-admins"
	if kind == "asset" {
		scope = "asset-active-managers"
	}
	audience := active
	change := "review"
	switch next {
	case "A":
		change = "restored"
	case "UR":
	case "I", "D", "B":
		change = "unavailable"
		audience = nil
		if kind == "event" {
			scope = "event-members"
			admins := adminIDs(row)
			for _, uid := range members {
				if !slices.Contains(admins, uid) {
					audience = append(audience, uid)
				}
			}
		} else {
			scope = "asset-requesters"
			requests, _ := row["requests"].(bson.A)
			for _, raw := range requests {
				r, _ := raw.(bson.M)
				if uid := statusText(r, "userId"); uid != statusText(row, "ownerUserId") {
					audience = append(audience, uid)
				}
			}
		}
	default:
		return nil
	}
	audience = util.DistinctIDs(audience)
	if len(audience) == 0 {
		return nil
	}
	name := kind + "-" + change
	title := cmp.Or(statusText(row, "title"), s.Labels[kind])
	key := "notification.kind." + name + "."
	const icon = "/assets/logo/heart.webp"
	return &notify.NotificationIntent{Type: name, EntityType: kind, EntityID: id, RecipientScope: scope, RecipientUserIDs: audience, Title: s.Labels[key+"title"], Body: strings.ReplaceAll(s.Labels[key+"message"], "{"+kind+"Title}", title), ClickURL: "/game", IconURL: cmp.Or(statusText(row, "imageUrl"), icon), BadgeURL: icon, Tag: name + "-" + id, Payload: map[string]string{kind + "Id": id, kind + "Title": title, kind + "Status": next, "previousStatus": previous}, CreatedUser: statusText(row, "updatedUser")}
}
