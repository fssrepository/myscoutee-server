package service

import (
	"cmp"
	"context"
	"math"
	"slices"
	"strings"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	profiles "github.com/fssrepository/myscoutee-server/go/domain/accounts/api"
	contacts "github.com/fssrepository/myscoutee-server/go/domain/accounts/repository"
	ratings "github.com/fssrepository/myscoutee-server/go/domain/affinity/api"
	"github.com/fssrepository/myscoutee-server/go/domain/events/dto"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

type inviteCandidate struct {
	id, at, where string
	affinity      float64
	met           int64
}
type invitePage struct {
	page, size int
	card       func(bson.M) bson.M
}

func (p invitePage) result(items []bson.M, total int64) bson.M {
	if items == nil {
		items = []bson.M{}
	}
	return bson.M{"items": items, "total": min(total, math.MaxInt32), "page": p.page, "pageSize": p.size}
}
func (p invitePage) entry(c inviteCandidate, u bson.M) bson.M {
	gender, avatar := "man", ""
	if memberText(u, "gender") == "woman" {
		gender = "woman"
	}
	if images := accounts.ProfileStrings(u["images"]); len(images) > 0 {
		avatar = images[0]
	}
	return bson.M{"id": c.id, "userId": c.id, "name": memberText(u, "name"), "initials": memberText(u, "initials"), "gender": gender, "city": memberText(u, "city"), "statusText": memberText(u, "statusText"), "role": "Member", "status": "pending", "pendingSource": "admin", "requestKind": "invite", "invitedByUserId": nil, "invitedByActiveUser": true, "metAtIso": c.at, "actionAtIso": c.at, "metWhere": c.where, "avatarUrl": avatar, "profile": p.card(u), "involvements": bson.A{}, "revision": c.at, "attendanceStatus": nil, "checkedInAtIso": nil, "checkedInByUserId": nil, "checkedInTicketId": nil, "managerGrantedByUserId": nil, "organizerOnly": false, "votingEligible": false}
}
func (p invitePage) render(ctx context.Context, db *mongo.Database, candidates []inviteCandidate, total int64) (bson.M, error) {
	ids := make([]string, 0, len(candidates))
	for _, c := range candidates {
		ids = append(ids, c.id)
	}
	users, err := memberProfiles(ctx, db, ids, nil)
	if err != nil {
		return nil, err
	}
	items := make([]bson.M, 0, len(candidates))
	for _, c := range candidates {
		if u := users[c.id]; u != nil {
			items = append(items, p.entry(c, u))
		}
	}
	return p.result(items, total), nil
}
func inviteOwner(kind string) bool {
	switch kind {
	case "event", "asset", "group", "subEvent", "community":
		return true
	}
	return false
}
func InviteCandidates(ctx context.Context, db *mongo.Database, user bson.M, q dto.InviteCandidatesRequest, card func(bson.M) bson.M) (bson.M, error) {
	p := invitePage{page: max(0, int(q.Page)), size: 16, card: card}
	if q.PageSize != nil {
		p.size = min(100, max(1, int(*q.PageSize)))
	}
	kind, id, actor := strings.TrimSpace(q.OwnerType), strings.TrimSpace(q.OwnerID), memberText(user, "userId")
	if !inviteOwner(kind) || id == "" || actor == "" {
		return p.result(nil, 0), nil
	}
	if q.Purpose == "payment" {
		if kind != "asset" || id != actor {
			return p.result(nil, 0), nil
		}
		return p.paymentMembers(ctx, db, actor, memberText(user, "workspaceGroupId"))
	}
	rows, err := store.Find[bson.M](ctx, db.Collection("activityMembers"), bson.M{"ownerType": kind, "ownerId": id}, options.Find().SetProjection(bson.M{"userId": 1, "status": 1, "actionAtIso": 1, "metAtIso": 1, "metWhere": 1, "requestKind": 1, "organizerOnly": 1, "role": 1}))
	if err != nil {
		return nil, err
	}
	parentKind, parentID := strings.TrimSpace(q.ParentOwnerType), strings.TrimSpace(q.ParentOwnerID)
	if kind != "event" && parentID != "" && inviteOwner(parentKind) {
		return p.parentMembers(ctx, db, actor, parentKind, parentID, kind, rows, q)
	}
	return p.metCandidates(ctx, db, actor, kind, rows, q)
}

func (p invitePage) paymentMembers(ctx context.Context, db *mongo.Database, actor, workspace string) (bson.M, error) {
	users := db.Collection("users")
	filter := bson.M{"workspaceGroupId": workspace, "userId": bson.M{"$ne": actor}, "profileStatus": bson.M{"$nin": bson.A{"deleted", "blocked", "inactive"}}}
	offset := int64(p.page) * int64(p.size)
	opts := options.Find().SetSort(bson.D{{Key: "name", Value: 1}, {Key: "userId", Value: 1}}).SetLimit(int64(p.size))
	if offset > 0 {
		opts.SetSkip(offset)
	}
	rows, err := store.Find[bson.M](ctx, users, filter, opts)
	if err != nil {
		return nil, err
	}
	total, err := store.PageTotal(ctx, users, filter, offset, int64(p.size), len(rows))
	if err != nil {
		return nil, err
	}
	items := make([]bson.M, 0, len(rows))
	for _, row := range rows {
		items = append(items, p.entry(inviteCandidate{id: memberText(row, "userId")}, row))
	}
	return p.result(items, total), nil
}

func memberCandidate(row bson.M, now string) inviteCandidate {
	return inviteCandidate{id: memberText(row, "userId"), at: cmp.Or(memberText(row, "actionAtIso"), memberText(row, "metAtIso"), now), where: cmp.Or(memberText(row, "metWhere"), "Parent member")}
}

func (p invitePage) parentMembers(ctx context.Context, db *mongo.Database, actor, parentKind, parentID, kind string, rows []bson.M, q dto.InviteCandidatesRequest) (bson.M, error) {
	existing, pending := q.ExistingMemberUserIDs, q.PendingInviteUserIDs
	var saved []string
	pendingRows := map[string]bson.M{}
	if kind != "community" {
		for _, row := range rows {
			uid := memberText(row, "userId")
			switch memberStatus(row) {
			case "accepted":
				if existing == nil && row["organizerOnly"] != true {
					saved = append(saved, uid)
				}
			case "pending":
				if existing == nil {
					saved = append(saved, uid)
				}
				if q.PendingInviteUserIDs == nil {
					pending = append(pending, uid)
				}
				if pendingRows[uid] == nil {
					pendingRows[uid] = row
				}
			}
		}
	}
	pending = slices.DeleteFunc(util.DistinctIDs(pending), func(id string) bool { return id == actor })
	exclude := append([]string{actor}, existing...)
	exclude = append(exclude, saved...)
	exclude = append(exclude, pending...)
	filter := bson.M{"ownerType": parentKind, "ownerId": parentID, "status": "accepted", "userId": bson.M{"$nin": util.DistinctIDs(exclude)}}
	members := db.Collection("activityMembers")
	start := int64(p.page) * int64(p.size)
	first := int(min(start, int64(len(pending))))
	now := util.ISO(time.Now())
	selected := make([]inviteCandidate, 0, p.size)
	for _, uid := range pending[first:min(len(pending), first+p.size)] {
		c := inviteCandidate{id: uid, at: now, where: "Pending invitation"}
		if row := pendingRows[uid]; row != nil {
			c = memberCandidate(row, now)
		}
		selected = append(selected, c)
	}
	offset := max(0, start-int64(len(pending)))
	pendingOnPage := len(selected)
	available := p.size - pendingOnPage
	if available > 0 {
		opts := options.Find().SetProjection(bson.M{"userId": 1, "actionAtIso": 1, "metAtIso": 1, "metWhere": 1}).SetSort(bson.D{{Key: "actionAtIso", Value: -1}, {Key: "userId", Value: 1}}).SetLimit(int64(available))
		if offset > 0 {
			opts.SetSkip(offset)
		}
		parent, err := store.Find[bson.M](ctx, members, filter, opts)
		if err != nil {
			return nil, err
		}
		for _, row := range parent {
			selected = append(selected, memberCandidate(row, now))
		}
	}
	count, err := store.PageTotal(ctx, members, filter, offset, int64(available), len(selected)-pendingOnPage)
	if err != nil {
		return nil, err
	}
	return p.render(ctx, db, selected, count+int64(len(pending)))
}

func inviteDate(s string) int64 {
	if d := util.ParseInstant(s); d != nil {
		return d.UnixMilli()
	}
	return 0
}

func (p invitePage) metCandidates(ctx context.Context, db *mongo.Database, actor, kind string, rows []bson.M, q dto.InviteCandidatesRequest) (bson.M, error) {
	now := time.Now()
	stamp := util.ISO(now)
	blocked := map[string]bool{actor: true}
	for _, id := range util.DistinctIDs(q.ExistingMemberUserIDs) {
		blocked[id] = true
	}
	if kind == "asset" {
		ids, err := contacts.SavedCandidateIDs(ctx, db, actor)
		if err != nil {
			return nil, err
		}
		for _, id := range ids {
			blocked[id] = true
		}
	}
	var pending []inviteCandidate
	for _, row := range rows {
		uid := memberText(row, "userId")
		switch memberStatus(row) {
		case "accepted":
			if kind == "community" || row["organizerOnly"] != true {
				blocked[uid] = true
			}
		case "pending":
			blocked[uid] = true
			if uid != "" && uid != actor && (kind != "community" || row["requestKind"] == "invite") {
				c := memberCandidate(row, stamp)
				c.met = inviteDate(memberText(row, "actionAtIso"))
				pending = append(pending, c)
			}
		}
	}
	slices.SortStableFunc(pending, func(a, b inviteCandidate) int { return cmp.Compare(b.met, a.met) })
	rates, err := ratings.SingleMeetings(ctx, db, actor)
	if err != nil {
		return nil, err
	}
	signals := make([]inviteCandidate, 0, len(rates))
	byID := map[string]int{}
	for _, rate := range rates {
		uid := strings.TrimSpace(rate.Owner)
		if uid == actor {
			uid = strings.TrimSpace(rate.Related)
		}
		if uid == "" || blocked[uid] {
			continue
		}
		at := cmp.Or(strings.TrimSpace(rate.Created), strings.TrimSpace(rate.Updated), stamp)
		if d := util.ParseInstant(at); d != nil && d.After(now) {
			continue
		}
		c := inviteCandidate{id: uid, at: at, where: cmp.Or(strings.TrimSpace(rate.EventName), "Met on MyScoutee"), affinity: max(0, rate.Affinity), met: inviteDate(at)}
		if i, ok := byID[uid]; ok {
			prev := signals[i]
			if c.met > prev.met || c.met == prev.met && c.affinity > prev.affinity {
				signals[i] = c
			}
		} else {
			byID[uid] = len(signals)
			signals = append(signals, c)
		}
	}
	relevant := strings.TrimSpace(q.Sort) == "relevant"
	slices.SortStableFunc(signals, func(a, b inviteCandidate) int {
		byDate, byAffinity := cmp.Compare(b.met, a.met), cmp.Compare(b.affinity, a.affinity)
		if relevant {
			return cmp.Or(byAffinity, byDate)
		}
		return cmp.Or(byDate, byAffinity)
	})
	all := append(pending, signals...)
	ids := make([]string, 0, len(all))
	for _, c := range all {
		ids = append(ids, c.id)
	}
	users, err := memberProfiles(ctx, db, ids, bson.M{"operator": 1, "profileStatus": 1, "status": 1, "name": 1, "age": 1, "images": 1, "locationCoordinates": 1})
	if err != nil {
		return nil, err
	}
	visible := slices.DeleteFunc(all, func(c inviteCandidate) bool { return !profiles.ActivityRateVisible(users[c.id]) })
	start := int(min(int64(len(visible)), int64(p.page)*int64(p.size)))
	return p.render(ctx, db, visible[start:min(len(visible), start+p.size)], int64(len(visible)))
}
