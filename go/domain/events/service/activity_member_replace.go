package service

import (
	"cmp"
	"context"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	notify "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/api"
	access "github.com/fssrepository/myscoutee-server/go/domain/access/security"
	"github.com/fssrepository/myscoutee-server/go/domain/events/dto"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"slices"
	"strings"
	"time"
)

type MemberReplacement struct {
	Kind, ID, Actor, EventID, SubEventID string
	Source                               bson.M
	Existing, Entries                    []bson.M
	CanManage                            bool
	current, requested                   map[string]bson.M
	managers                             map[string]bool
}

func managerRole(role string) bool { return role == "Admin" || role == "Manager" }

func (p *MemberReplacement) role(row bson.M) string { return roleOf(row, p.Source, p.managers) }

func (p *MemberReplacement) admin(uid string) bool {
	row := p.current[uid]
	return ticketAdmin(p.Source, uid) || row != nil && memberStatus(row) == "accepted" && p.role(row) == "Admin"
}

func (p *MemberReplacement) invitesOnly() bool {
	if actor := p.current[p.Actor]; actor == nil || memberStatus(actor) != "accepted" {
		return false
	}
	for uid, current := range p.current {
		if memberStatus(current) == "deleted" {
			continue
		}
		next := p.requested[uid]
		if next == nil || memberStatus(current) != memberStatus(next) || p.role(current) != memberText(next, "role") || (current["organizerOnly"] == true) != (next["organizerOnly"] == true) {
			return false
		}
		for _, key := range []string{"pendingSource", "requestKind", "invitedByUserId"} {
			if memberText(current, key) != memberText(next, key) {
				return false
			}
		}
	}
	added := false
	for uid, entry := range p.requested {
		if m := p.current[uid]; m != nil && memberStatus(m) != "deleted" {
			continue
		}
		source, kind, _ := memberRequest(entry, memberStatus(entry))
		inviter := memberText(entry, "invitedByUserId")
		if source != "admin" || kind != "invite" && kind != "waitlist-invite" || managerRole(memberText(entry, "role")) || inviter != "" && inviter != p.Actor {
			return false
		}
		added = true
	}
	return added
}

func (p *MemberReplacement) validEvent() bool {
	if !p.CanManage && !p.invitesOnly() {
		return false
	}
	creator := memberText(p.Source, "creatorUserId")
	for uid, current := range p.current {
		next := p.requested[uid]
		if invitation(current) {
			if next != nil && memberStatus(next) == "accepted" {
				return false
			}
			if next == nil && uid != p.Actor && memberText(current, "invitedByUserId") != p.Actor {
				return false
			}
		}
		if uid != creator && p.Actor != creator && memberStatus(current) == "accepted" && p.role(current) == "Admin" {
			if next == nil || uid != p.Actor && memberText(next, "role") != "Admin" {
				return false
			}
		}
	}
	if !p.admin(p.Actor) {
		for uid, next := range p.requested {
			current := p.current[uid]
			if memberText(next, "role") == "Admin" && (current == nil || memberStatus(current) != "accepted" || p.role(current) != "Admin") {
				return false
			}
		}
	}
	return true
}

func (p *MemberReplacement) validManaged() bool {
	for uid, current := range p.current {
		if memberStatus(current) == "deleted" {
			continue
		}
		next := p.requested[uid]
		if memberStatus(current) == "pending" && invitation(current) {
			if next == nil {
				if uid != p.Actor && memberText(current, "invitedByUserId") != p.Actor {
					return false
				}
			} else if memberStatus(next) != "pending" || memberText(next, "pendingSource") != memberText(current, "pendingSource") || memberText(next, "requestKind") != memberText(current, "requestKind") {
				return false
			}
			continue
		}
		role := p.role(current)
		changed := next == nil || memberStatus(next) != memberStatus(current) || memberText(next, "role") != role
		if changed && memberStatus(current) == "accepted" && managerRole(role) {
			return false
		}
		if changed && !p.CanManage && (next != nil || uid != p.Actor) {
			return false
		}
	}
	if p.CanManage {
		return true
	}
	actor := p.current[p.Actor]
	for uid, next := range p.requested {
		if current := p.current[uid]; current != nil && memberStatus(current) != "deleted" {
			continue
		}
		_, kind, _ := memberRequest(next, memberStatus(next))
		if actor == nil || memberStatus(actor) != "accepted" || kind != "invite" && kind != "waitlist-invite" {
			return false
		}
	}
	return true
}

func (p *MemberReplacement) index() bool {
	p.current, p.requested = map[string]bson.M{}, map[string]bson.M{}
	keyOwner := map[string]string{}
	for _, row := range p.Existing {
		uid := memberText(row, "userId")
		if uid == "" {
			continue
		}
		p.current[uid] = row
		if key := memberText(row, "syncKey"); key != "" {
			keyOwner[key] = uid
		}
	}
	for _, row := range p.Entries {
		uid := memberText(row, "userId")
		if uid == "" {
			continue
		}
		// A sync key cannot transfer another user's stored membership or ticket history.
		if prior := keyOwner[memberText(row, "id")]; prior != "" && prior != uid || p.requested[uid] != nil {
			return false
		}
		p.requested[uid] = row
	}
	return true
}

func (p *MemberReplacement) managedRuntime() string {
	var runtime, stage string
	id := p.ID
	switch p.Kind {
	case "subEvent":
	case "group":
		if p.EventID == "" {
			return ""
		}
		runtime, stage = groupCounterScope(id)
		if strings.Contains(id, ":group:") {
			if runtime == "" || strings.HasSuffix(id, ":group:") {
				return ""
			}
			// Generated group IDs include the stage again.
			runtime = strings.TrimSuffix(runtime, ":"+stage)
		} else if runtime == "" {
			// Older groups use <event>:<stage>:<groupId>.
			i := strings.LastIndexByte(id, ':')
			if i <= 0 || i == len(id)-1 {
				return ""
			}
			id = id[:i]
		}
	default:
		return ""
	}
	if runtime == "" {
		i := strings.LastIndexByte(id, ':')
		if i <= 0 {
			return ""
		}
		runtime, stage = id[:i], id[i+1:]
	}
	if stage == "" || p.SubEventID != "" && p.SubEventID != stage ||
		p.EventID != "" && p.EventID != runtime && p.EventID != AuthorizationEventID(runtime, "") {
		return ""
	}
	return runtime
}

func PrepareMemberReplacement(ctx context.Context, db *mongo.Database, user bson.M, q dto.MembersReplaceRequest) (*MemberReplacement, int) {
	p := &MemberReplacement{Kind: strings.TrimSpace(q.Owner.Kind), ID: strings.TrimSpace(q.Owner.ID), Actor: memberText(user, "userId"), EventID: strings.TrimSpace(q.EventID), SubEventID: strings.TrimSpace(q.SubEventID), Entries: q.Members}
	if p.Kind == "community" {
		return nil, 405
	}
	if !inviteOwner(p.Kind) || p.ID == "" {
		return nil, 200
	}
	if p.Actor == "" {
		return nil, 401
	}
	rows, err := store.Find[bson.M](ctx, db.Collection("activityMembers"), bson.M{"ownerType": p.Kind, "ownerId": p.ID})
	if err != nil {
		return nil, 503
	}
	p.Existing = rows
	if !p.index() {
		return nil, 409
	}
	actor := p.current[p.Actor]
	if p.Kind == "event" {
		p.Source, err = memberEvent(ctx, db, p.ID, true)
		if err != nil {
			return nil, 503
		}
		if p.Source == nil || memberText(p.Source, "workspaceGroupId") != memberText(user, "workspaceGroupId") {
			return nil, 403
		}
		p.managers, err = loadEventManagers(ctx, db, p.ID)
		if err != nil {
			return nil, 503
		}
		p.CanManage, err = access.CanApplyEventMemberAction(ctx, db, "event.member.manage", p.Source, p.Actor, p.Actor, actor)
		if err != nil {
			return nil, 503
		}
		if !p.validEvent() {
			return nil, 403
		}
		return p, 200
	}
	p.CanManage = actor != nil && memberStatus(actor) == "accepted" && managerRole(memberText(actor, "role"))
	if p.Kind == "asset" {
		asset, err := store.One[bson.M](db.Collection("assets").FindOne(ctx, bson.M{"assetId": p.ID}))
		if err != nil {
			return nil, 503
		}
		if asset != nil {
			p.Source = *asset
			p.CanManage = p.CanManage || memberText(p.Source, "ownerUserId") == p.Actor
		}
	} else if p.Kind == "subEvent" && p.EventID != "" {
		p.Source, err = memberEvent(ctx, db, p.EventID, true)
		if err != nil {
			return nil, 503
		}
	}
	if !p.CanManage {
		if runtime := p.managedRuntime(); runtime != "" {
			var slot bson.M
			if p.Kind == "subEvent" && p.EventID == runtime {
				slot = p.Source
			}
			p.CanManage, err = canManageRuntime(ctx, db, runtime, p.Actor, memberText(user, "workspaceGroupId"), slot)
			if err != nil {
				return nil, 503
			}
		}
	}
	if !p.validManaged() {
		return nil, 403
	}
	return p, 200
}

type ReplacementChanges struct {
	At                        string
	Members                   []bson.M
	Removed, Joined, Departed []string
}

func (p *MemberReplacement) creator() string {
	switch p.Kind {
	case "event", "subEvent":
		return memberText(p.Source, "creatorUserId")
	case "asset":
		return memberText(p.Source, "ownerUserId")
	}
	return ""
}

func (p *MemberReplacement) buildEntry(entry bson.M, uid, now string, creator, automatic bool) bson.M {
	current := p.current[uid]
	next := bson.M{"ownerType": p.Kind, "ownerId": p.ID, "userId": uid, "updatedUser": p.Actor, "updatedDate": now}
	if memberText(current, "syncKey") == "" {
		next["syncKey"] = util.UUID()
	} else {
		next["syncKey"] = memberText(current, "syncKey")
	}
	next["createdDate"] = cmp.Or(memberText(current, "createdDate"), now)
	next["createdUser"] = memberText(current, "createdUser")
	if current == nil {
		next["createdUser"] = p.Actor
	}
	row := entry
	if automatic {
		row = current
		if current == nil {
			next["createdUser"] = uid
			if p.Kind == "asset" {
				row = bson.M{"actionAtIso": cmp.Or(memberText(p.Source, "updatedDate"), memberText(p.Source, "createdDate")), "metWhere": cmp.Or(memberText(p.Source, "city"), memberText(p.Source, "title"))}
			} else {
				row = bson.M{"actionAtIso": memberText(p.Source, "startAtIso"), "metWhere": memberText(p.Source, "location")}
			}
		}
	}
	next["actionAtIso"] = cmp.Or(memberText(row, "actionAtIso"), now)
	next["metAtIso"] = cmp.Or(memberText(row, "metAtIso"), memberText(next, "actionAtIso"))
	next["metWhere"] = memberText(row, "metWhere")
	next["organizerOnly"] = row["organizerOnly"] == true
	next["status"] = memberStatus(entry)
	next["pendingSource"], next["requestKind"], _ = memberRequest(entry, memberStatus(entry))
	next["invitedByUserId"] = nil
	if creator {
		next["role"] = "Admin"
		if p.Kind == "asset" {
			next["role"] = "Manager"
		}
		next["status"], next["pendingSource"], next["requestKind"], next["managerGrantedByUserId"] = "accepted", nil, nil, nil
		return next
	}
	role := memberText(entry, "role")
	if !managerRole(role) || p.Kind == "asset" && role == "Admin" {
		role = p.role(next)
	}
	next["role"] = role
	if next["status"] == "pending" {
		inviter := memberText(current, "invitedByUserId")
		switch {
		case memberStatus(current) == "pending" && invitation(current) && inviter != "":
			next["invitedByUserId"] = inviter
		case next["requestKind"] == "approval":
			if id := cmp.Or(memberText(entry, "invitedByUserId"), inviter); id != "" {
				next["invitedByUserId"] = id
			}
		case next["requestKind"] == "invite" || next["requestKind"] == "waitlist-invite":
			next["invitedByUserId"] = p.Actor
		}
	}
	if p.Kind == "event" && next["requestKind"] == "invite" && !invitation(current) {
		organizer := p.admin(p.Actor) || memberStatus(p.current[p.Actor]) == "accepted" && managerRole(memberText(p.current[p.Actor], "role"))
		issueVIP(next, current, organizer, p.Source["pricing"], now)
	}
	return next
}

func (p *MemberReplacement) Build(now string) (*ReplacementChanges, int) {
	changes := &ReplacementChanges{At: now}
	owner := p.creator()
	for _, entry := range p.Entries {
		uid := memberText(entry, "userId")
		if uid == "" {
			continue
		}
		changes.Members = append(changes.Members, p.buildEntry(entry, uid, now, uid == owner, false))
	}
	if owner != "" && p.requested[owner] == nil {
		changes.Members = append(changes.Members, p.buildEntry(nil, owner, now, true, true))
	}
	if p.Kind == "event" {
		occupied := 0
		for _, row := range changes.Members {
			if occupiesCapacity(row) {
				occupied++
			}
			uid := memberText(row, "userId")
			if memberStatus(row) == "accepted" && row["role"] != "Admin" && (p.current[uid] == nil || memberStatus(p.current[uid]) != "accepted") {
				changes.Joined = append(changes.Joined, uid)
			}
		}
		if n := accounts.Count(p.Source["capacityTotal"]); n > 0 && occupied > n {
			return nil, 409
		}
	}
	for _, old := range p.Existing {
		uid := memberText(old, "userId")
		if uid == "" || uid == owner || p.requested[uid] != nil || slices.Contains([]string{"removed", "deleted", "suppressed"}, memberStatus(old)) {
			continue
		}
		patch := DeletedMemberFields(p.Actor, now)
		patch["status"], patch["userId"], patch["role"] = "removed", uid, memberText(old, "role")
		changes.Members = append(changes.Members, patch)
		changes.Removed = append(changes.Removed, uid)
		if memberStatus(old) == "accepted" {
			changes.Departed = append(changes.Departed, uid)
		}
	}
	return changes, 200
}

func (p *MemberReplacement) Save(ctx context.Context, db *mongo.Database, changes *ReplacementChanges) int {
	var writes memberWrites
	for _, patch := range changes.Members {
		writes.add(p.current[memberText(patch, "userId")], patch)
	}
	return writes.save(ctx, db)
}

// ReplaceMembers shares the same event lock as joins, approvals and waitlist changes.
func ReplaceMembers(ctx context.Context, db *mongo.Database, user bson.M, q dto.MembersReplaceRequest, apply func(*MemberReplacement, *ReplacementChanges) int) int {
	if strings.TrimSpace(q.Owner.Kind) == "event" {
		lock := eventJoinLock(strings.TrimSpace(q.Owner.ID))
		lock.Lock()
		defer lock.Unlock()
	}
	p, code := PrepareMemberReplacement(ctx, db, user, q)
	if code != 200 || p == nil {
		return code
	}
	c, code := p.Build(util.ISO(time.Now()))
	if code != 200 {
		return code
	}
	return apply(p, c)
}

func (p *MemberReplacement) RefreshParent(ctx context.Context, db *mongo.Database) error {
	if p.Kind == "group" {
		return syncTournamentParent(ctx, db, p.EventID, p.SubEventID)
	}
	if p.Kind == "subEvent" && p.EventID != "" && p.SubEventID != "" {
		return refreshSubEventMembers(ctx, db, p.ID)
	}
	return nil
}

type MemberMessage struct{ Body, Kind string }

func (p *MemberReplacement) FinishEvent(ctx context.Context, db *mongo.Database, c *ReplacementChanges, outbox notify.NotificationDelivery, finish FinalizeReservation) ([]string, []MemberMessage, error) {
	if _, err := refreshWithWaitlist(ctx, db, p.Source, true, outbox); err != nil {
		return nil, nil, err
	}
	for _, uid := range c.Joined {
		if err := finish(ctx, db, uid, p.ID, false); err != nil {
			return nil, nil, err
		}
	}
	if err := reconcileParticipation(ctx, db, p.ID, nil); err != nil {
		return nil, nil, err
	}
	if err := refreshEventMembers(ctx, db, p.ID, true); err != nil {
		return nil, nil, err
	}
	change := EventRemoval{EventMemberStatus: EventMemberStatus{Event: p.Source, At: c.At, Action: "removed", Description: "removed from"}}
	if err := removalAudience(ctx, db, p.ID, &change); err != nil {
		return nil, nil, err
	}
	profiles, err := memberProfiles(ctx, db, slices.Concat(c.Joined, c.Departed), bson.M{"name": 1})
	if err != nil {
		return nil, nil, err
	}
	name := func(uid string) string { return cmp.Or(memberText(profiles[uid], "name"), uid) }
	var messages []MemberMessage
	for _, uid := range c.Joined {
		messages = append(messages, MemberMessage{name(uid) + " joined the event.", "member-joined"})
	}
	for _, uid := range c.Departed {
		change.Name = name(uid)
		if err := NotifyEventMemberStatus(ctx, outbox, &change.EventMemberStatus, uid, p.Actor); err != nil {
			return nil, nil, err
		}
		if uid == p.Actor {
			messages = append(messages, MemberMessage{change.Name + " left the event.", "member-left"})
		} else {
			messages = append(messages, MemberMessage{change.Name + " was removed from the event.", "member-removed"})
		}
	}
	return change.ChatUsers, messages, nil
}
