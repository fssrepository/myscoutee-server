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
	access "github.com/fssrepository/myscoutee-server/go/domain/access/security"
	"github.com/fssrepository/myscoutee-server/go/domain/events/document"
	"github.com/fssrepository/myscoutee-server/go/domain/events/dto"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
)

func canManageRuntime(ctx context.Context, db *mongo.Database, runtime, actor, workspace string, slot bson.M) (bool, error) {
	parent := AuthorizationEventID(runtime, "")
	if runtime != parent {
		if slot == nil {
			var err error
			slot, err = memberEvent(ctx, db, runtime, true)
			if err != nil {
				return false, err
			}
		}
		if slot != nil && (memberText(slot, "parentEventId") != parent || memberText(slot, "workspaceGroupId") != workspace) {
			return false, nil
		}
	}
	return access.CanManageMembers(ctx, db, "event", parent, actor, workspace)
}

type ManagedMemberAction struct {
	Kind, ID, Actor, Target, Action, Event, Stage, Runtime, Workspace string
	Asset, Stored, Current                                            bson.M
	Scoped, Manager, Successor, ApproveFirst                          bool
}

func (m *ManagedMemberAction) manages(ctx context.Context, db *mongo.Database, uid string, rows []bson.M) (bool, error) {
	if uid == "" {
		return false, nil
	}
	if uid == memberText(m.Asset, "ownerUserId") {
		return true, nil
	}
	for _, row := range rows {
		if memberText(row, "userId") == uid && memberStatus(row) == "accepted" && managerRole(memberText(row, "role")) {
			return true, nil
		}
	}
	if m.Runtime == "" {
		return false, nil
	}
	return canManageRuntime(ctx, db, m.Runtime, uid, m.Workspace, nil)
}

func (m *ManagedMemberAction) organizer() bool {
	return m.Action == "set-organizer-only" || m.Action == "set-participant"
}

func (m *ManagedMemberAction) allowsOrganizer(ctx context.Context, db *mongo.Database) (bool, error) {
	if m.Kind == "asset" {
		return m.Scoped || m.Manager, nil
	}
	if !m.Manager || m.Runtime == "" {
		return false, nil
	}
	event, err := memberEvent(ctx, db, m.Runtime, true)
	if err != nil {
		return false, err
	}
	stage := tournamentStage(event, m.Stage)
	if stage == nil || memberText(stage, "id") != m.Stage {
		return false, nil
	}
	if document.IsTournamentStage(stage) && slices.Contains([]string{"A", "SR", "F", "S"}, strings.ToUpper(memberText(stage, "stageStatus"))) {
		return false, nil
	}
	if m.Kind == "subEvent" {
		return m.ID == m.Runtime+":"+m.Stage, nil
	}
	groups, _ := stage["groups"].(bson.A)
	for _, v := range groups {
		group, _ := v.(bson.M)
		if m.ID == m.Runtime+":"+m.Stage+":"+memberText(group, "id") {
			return true, nil
		}
	}
	return false, nil
}

func (m *ManagedMemberAction) patch(now string) (bson.M, string) {
	state := memberStatus(m.Current)
	self := m.Actor == m.Target
	role := roleOf(m.Current, m.Asset, nil)
	managed := managerRole(role)
	patch := bson.M{"actionAtIso": now, "updatedDate": now, "updatedUser": m.Actor}
	if m.organizer() {
		if !self || state != "accepted" && state != "pending" || !m.Manager && !m.Scoped {
			return nil, ""
		}
		patch["organizerOnly"] = m.Action == "set-organizer-only"
		if m.Scoped {
			for _, k := range []string{"role", "status", "pendingSource", "requestKind"} {
				patch[k] = m.Current[k]
			}
			if m.Stored == nil {
				patch["syncKey"] = "asset-organizer:" + m.ID + ":" + m.Target
				patch["ownerType"], patch["ownerId"], patch["userId"] = m.Kind, m.ID, m.Target
				patch["createdDate"], patch["createdUser"] = now, m.Actor
				patch["metAtIso"], patch["metWhere"] = m.Current["metAtIso"], m.Current["metWhere"]
			}
		}
		if m.Action == "set-participant" {
			return patch, "event.member.participant"
		}
		return patch, "event.member.organizer-only"
	}
	invited := state == "pending" && invitation(m.Current)
	approval := state == "pending" && !invited && memberText(m.Current, "requestKind") != "payment"
	protected := m.Target == memberText(m.Asset, "ownerUserId") || m.Stored != nil && memberStatus(m.Stored) == "accepted" && managerRole(memberText(m.Stored, "role"))
	ownerRemoval := m.Action == "remove" && m.Actor == memberText(m.Asset, "ownerUserId") && !self && managed && state == "accepted"
	switch {
	case invited:
		if !(self && m.Action == "accept" || m.Action == "remove" && (self || m.Manager || m.Actor == memberText(m.Current, "invitedByUserId"))) {
			return nil, ""
		}
	case approval && (m.Manager || self && m.Action == "remove"):
	case m.Action == "step-down-admin" && self && managed && state == "accepted" && m.Successor:
	case m.Action == "remove" && self && m.Kind != "asset" && state == "accepted" && !managed && !protected:
	case !m.Manager || self || protected && !ownerRemoval:
		return nil, ""
	}
	patch["pendingSource"], patch["requestKind"], patch["invitedByUserId"] = nil, nil, nil
	switch m.Action {
	case "accept":
		if !invited && !approval {
			return nil, ""
		}
		patch["status"] = "accepted"
		if m.ApproveFirst {
			patch["status"], patch["pendingSource"], patch["requestKind"] = "pending", "member", "approval"
			patch["invitedByUserId"] = m.Current["invitedByUserId"]
		}
		return patch, "event.member.accepted"
	case "remove":
		return DeletedMemberFields(m.Actor, now), "event.member.removed"
	case "disqualify":
		if state == "accepted" {
			patch["status"] = "disqualified"
			return patch, "event.member.disqualified"
		}
	case "reinstate":
		if state == "disqualified" {
			patch["status"] = "accepted"
			return patch, "event.member.reinstated"
		}
	case "promote-admin":
		if state == "accepted" && memberText(m.Current, "role") != "Admin" {
			patch["role"] = "Admin"
			return patch, "event.member.admin-promoted"
		}
	case "step-down-admin":
		if state == "accepted" && managed {
			patch["role"] = "Member"
			return patch, "event.member.admin-stepped-down"
		}
	}
	return nil, ""
}

// ApplyManagedAction uses the same booking and membership writers as replacement,
// but changes only the selected member. A denied transition returns the unchanged roster.
func ApplyManagedAction(ctx context.Context, db *mongo.Database, user bson.M, q dto.MembersRequest, saveAsset func(*ManagedMemberAction, bson.M) int) (string, int) {
	m := ManagedMemberAction{Kind: strings.TrimSpace(q.Owner.Kind), ID: strings.TrimSpace(q.Owner.ID), Actor: memberText(user, "userId"), Target: strings.TrimSpace(q.TargetUserID), Action: strings.ToLower(strings.TrimSpace(q.Action)), Event: strings.TrimSpace(q.EventID), Stage: strings.TrimSpace(q.SubEventID), Workspace: memberText(user, "workspaceGroupId")}
	if m.Actor == "" || m.ID == "" || m.Target == "" || m.Action == "" {
		return "", 200
	}
	m.Scoped = m.Kind == "asset" && m.Event != "" && m.Stage != ""
	filter := bson.M{"ownerType": m.Kind, "ownerId": m.ID}
	actors := bson.M{"userId": bson.M{"$in": bson.A{m.Actor, m.Target}}}
	if m.Action == "step-down-admin" || m.Action == "accept" && m.Actor == m.Target && !m.Scoped {
		filter["$or"] = bson.A{actors, bson.M{"role": bson.M{"$in": bson.A{"Manager", "Admin"}}}}
	} else {
		maps.Copy(filter, actors)
	}
	rows, err := store.Find[bson.M](ctx, db.Collection("activityMembers"), filter)
	if err != nil {
		return "", 503
	}
	for _, row := range rows {
		if memberText(row, "userId") == m.Target {
			m.Stored = row
			break
		}
	}
	if m.Kind == "asset" {
		asset, err := store.One[bson.M](db.Collection("assets").FindOne(ctx, bson.M{"assetId": m.ID, "status": bson.M{"$ne": "T"}}))
		if err != nil {
			return "", 503
		}
		if asset == nil {
			return "", 200
		}
		m.Asset = *asset
	}
	existing := rows
	if m.Scoped {
		request := strings.TrimSpace(q.AssetRequestID)
		filtered := bson.A{}
		all, _ := m.Asset["requests"].(bson.A)
		for _, v := range all {
			req, _ := v.(bson.M)
			if req != nil && ScopedAssetRequest(req, m.Event, m.Stage) && !slices.Contains([]string{"D", "deleted"}, memberText(req, "status")) {
				filtered = append(filtered, req)
			}
		}
		asset := maps.Clone(m.Asset)
		asset["requests"] = filtered
		existing, err = scopedAssetRoster(ctx, db, asset, m.ID, m.Event, m.Stage, request, false, rows)
		if err != nil {
			return "", 503
		}
		m.Runtime = m.Event
	} else {
		m.Runtime = (&MemberReplacement{Kind: m.Kind, ID: m.ID, EventID: m.Event, SubEventID: m.Stage}).managedRuntime()
	}
	for _, row := range existing {
		if memberText(row, "userId") != m.Target {
			if memberStatus(row) == "accepted" && managerRole(roleOf(row, m.Asset, nil)) {
				m.Successor = true
			}
			continue
		}
		if m.Scoped {
			key := cmp.Or(memberText(row, "syncKey"), memberID(row))
			if id := strings.TrimSpace(q.AssetRequestID); id != "" && key != id {
				continue
			}
			if id := strings.TrimSpace(q.TargetMemberID); id != "" && key != id {
				continue
			}
		}
		if m.Current == nil {
			m.Current = row
		}
	}
	if m.Current == nil || memberStatus(m.Current) == "deleted" {
		return "", 200
	}
	m.Manager, err = m.manages(ctx, db, m.Actor, rows)
	if err != nil {
		return "", 503
	}
	if m.organizer() {
		ok, err := m.allowsOrganizer(ctx, db)
		if err != nil {
			return "", 503
		}
		if !ok {
			return "", 200
		}
	}
	if m.Action == "accept" && m.Actor == m.Target && !m.Scoped && memberStatus(m.Current) == "pending" && invitation(m.Current) {
		approved, err := m.manages(ctx, db, memberText(m.Current, "invitedByUserId"), rows)
		if err != nil {
			return "", 503
		}
		m.ApproveFirst = !approved
	}
	now := util.ISO(time.Now())
	patch, key := m.patch(now)
	if patch == nil {
		return "", 200
	}
	next := maps.Clone(m.Current)
	maps.Copy(next, patch)
	if m.Scoped && !m.organizer() {
		if code := saveAsset(&m, next); code != 200 {
			return "", code
		}
		if m.Action != "remove" || m.Stored == nil {
			return key, 200
		}
	}
	var writes memberWrites
	writes.add(m.Stored, patch)
	if code := writes.save(ctx, db); code != 200 {
		return "", code
	}
	switch m.Kind {
	case "subEvent":
		err = refreshSubEventMembers(ctx, db, m.ID)
	case "group":
		if m.Runtime != "" && m.Stage != "" {
			err = syncTournamentParent(ctx, db, m.Event, m.Stage)
		}
	case "asset":
		if m.Scoped && m.organizer() {
			err = RefreshResourceMetricsForScope(ctx, db, m.Event, m.Stage, m.Actor)
		}
		if !m.Scoped && !m.organizer() {
			if code := saveAsset(&m, next); code != 200 {
				return "", code
			}
		}
	}
	if err != nil {
		return "", 503
	}
	return key, 200
}
