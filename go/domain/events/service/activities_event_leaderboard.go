package service

import (
	"cmp"
	"context"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	access "github.com/fssrepository/myscoutee-server/go/domain/access/security"
	"github.com/fssrepository/myscoutee-server/go/domain/events/algorithm"
	"github.com/fssrepository/myscoutee-server/go/domain/events/algorithm/gen"
	"github.com/fssrepository/myscoutee-server/go/domain/events/document"
	"github.com/fssrepository/myscoutee-server/go/domain/events/dto"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"maps"
	"slices"
	"strconv"
	"strings"
	"time"
)

func leaderboardMode(s string) string {
	if strings.EqualFold(strings.TrimSpace(s), "Fifa") {
		return "Fifa"
	}
	return "Score"
}

func tournamentEvent(ctx context.Context, db *mongo.Database, id string) (bson.M, error) {
	if id == "" {
		return nil, nil
	}
	c := db.Collection("events")
	rows, err := store.Find[bson.M](ctx, c, bson.M{"sourceId": id})
	if err != nil {
		return nil, err
	}
	if len(rows) == 0 {
		row, err := store.One[bson.M](c.FindOne(ctx, bson.M{"_id": store.MongoID(id)}))
		if err != nil || row == nil {
			return nil, err
		}
		rows = []bson.M{*row}
	}
	var event bson.M
	for _, row := range rows {
		if event == nil || StoredStatus(row) == "A" && StoredStatus(event) != "A" || accounts.Count(row["acceptedMembers"]) >= accounts.Count(event["acceptedMembers"]) {
			event = row
		}
	}
	// The leaderboard uses definitions without calculating occurrence times.
	event["subEvents"] = tournamentStages(event)
	return event, nil
}

func tournamentStages(event bson.M) bson.A {
	stages, _ := event["subEvents"].(bson.A)
	if strings.EqualFold(memberText(event, "mode"), "Mingle") {
		cfg := resourceMap(event, "mingleConfiguration")
		stages = bson.A{}
		size := max(2, accounts.Count(cfg["groupSize"]))
		for n := 1; n <= max(1, accounts.Count(cfg["plannedRounds"])); n++ {
			num := strconv.Itoa(n)
			stages = append(stages, bson.M{"id": "mingle-round-" + num, "name": "Round " + num, "description": "Table assignment round", "location": event["location"], "tournamentGroupCapacityMin": size, "tournamentGroupCapacityMax": size, "capacityMin": size, "capacityMax": event["capacityMax"]})
		}
	} else if len(stages) == 0 {
		defs, _ := event["subEventDefinitions"].(bson.A)
		for i, v := range defs {
			if d, ok := v.(bson.M); ok {
				row := maps.Clone(d)
				num := strconv.Itoa(i + 1)
				row["id"] = cmp.Or(memberText(d, "id"), "subevent-"+num)
				row["name"] = cmp.Or(memberText(d, "name"), "Sub Event "+num)
				stages = append(stages, row)
			}
		}
	}
	return stages
}

func tournamentStage(event bson.M, id string) bson.M {
	stages, _ := event["subEvents"].(bson.A)
	if idx := resolveStageIndex(stages, id, nil); idx >= 0 {
		stage, _ := stages[idx].(bson.M)
		return stage
	}
	return nil
}

func canManageGroups(event bson.M, actor string) bool {
	return actor != "" && (memberText(event, "creatorUserId") == actor || memberText(event, "ownerUserId") == actor || slices.Contains(accounts.ProfileStrings(event["admins"]), actor))
}

type tournamentGroup = dto.EventTournamentGroup
type stageGroups struct {
	groups  []tournamentGroup
	runtime bson.M
	manual  []bson.M
}

func generatedGroups(ctx context.Context, db *mongo.Database, event, stage bson.M) ([]tournamentGroup, error) {
	groups := []tournamentGroup{}
	if stage == nil {
		return groups, nil
	}
	id := memberText(stage, "id")
	if strings.EqualFold(memberText(event, "mode"), "Mingle") {
		source := memberText(event, "sourceId")
		n, err := strconv.Atoi(strings.TrimPrefix(id, "mingle-round-"))
		if err != nil || n <= 0 {
			return groups, nil
		}
		round, err := store.One[bson.M](db.Collection("activityMingleRounds").FindOne(ctx, bson.M{"eventId": source, "roundNumber": n}))
		if round == nil || err != nil {
			return groups, err
		}
		tables, _ := (*round)["tables"].(bson.A)
		number := func(v any) int { table, _ := v.(bson.M); return accounts.Count(table["tableNumber"]) }
		slices.SortStableFunc(tables, func(a, b any) int { return cmp.Compare(number(a), number(b)) })
		for _, v := range tables {
			table, ok := v.(bson.M)
			if !ok {
				continue
			}
			users, _ := table["memberUserIds"].(bson.A)
			size := int32(len(users))
			num := strconv.Itoa(max(1, number(v)))
			groups = append(groups, tournamentGroup{ID: source + ":" + id + ":table:" + num, Name: "Table " + num, Source: "generated", CapacityMin: size, CapacityMax: size})
		}
		return groups, nil
	}
	count, err := stageGroupCount(event, stage)
	if err != nil {
		return nil, err
	}
	for i := range count {
		groups = append(groups, tournamentGroup{ID: id + ":group:" + strconv.Itoa(i+1), Name: "Group " + string(rune(uint16('A'+i))), Source: "generated", CapacityMin: int32(accounts.Count(stage["tournamentGroupCapacityMin"])), CapacityMax: int32(accounts.Count(stage["tournamentGroupCapacityMax"]))})
	}
	return groups, nil
}

func resolveGroups(ctx context.Context, db *mongo.Database, owner, sub string, event, stage bson.M) (stageGroups, error) {
	var result stageGroups
	automatic, err := generatedGroups(ctx, db, event, stage)
	if err != nil {
		return result, err
	}
	runtime, err := store.One[bson.M](db.Collection("activitySubEventStageRuntime").FindOne(ctx, bson.M{"ownerId": owner, "subEventId": sub}))
	if err != nil {
		return result, err
	}
	if runtime != nil {
		result.runtime = *runtime
		rows, err := store.Find[bson.M](ctx, db.Collection("activitySubEventGroups"), bson.M{"ownerId": memberID(*runtime), "status": bson.M{"$ne": "D"}})
		if err != nil {
			return result, err
		}
		result.manual = slices.DeleteFunc(rows, func(row bson.M) bool { return memberText(row, "groupId") == "" })
		slices.SortStableFunc(result.manual, func(a, b bson.M) int {
			if n := strings.Compare(memberText(a, "createdDate"), memberText(b, "createdDate")); n != 0 {
				return n
			}
			return algorithm.CompareIDs(memberText(a, "groupId"), memberText(b, "groupId"))
		})
	}
	result.groups = []tournamentGroup{}
	index := map[string]int{}
	put := func(g tournamentGroup) {
		if i, ok := index[g.ID]; ok {
			result.groups[i] = g
		} else {
			index[g.ID] = len(result.groups)
			result.groups = append(result.groups, g)
		}
	}
	for _, g := range automatic {
		put(g)
	}
	for _, row := range result.manual {
		lower := int32(accounts.Count(row["capacityMin"]))
		put(tournamentGroup{ID: memberText(row, "groupId"), Name: memberText(row, "name"), Source: "manual", CapacityMin: lower, CapacityMax: max(lower, int32(accounts.Count(row["capacityMax"])))})
	}
	return result, nil
}

func groupOwner(owner, sub, id string) string {
	if owner == "" || sub == "" || id == owner || strings.HasPrefix(id, owner+":") {
		return id
	}
	return owner + ":" + sub + ":" + id
}
func roomOwner(owner, sub, id string) string { return "random-room:" + owner + ":" + sub + ":" + id }

type groupRosters struct{ rooms, groups map[string][]bson.M }

func loadGroupRosters(ctx context.Context, db *mongo.Database, owner, sub string, groups []tournamentGroup, includeLegacy bool) (groupRosters, error) {
	result := groupRosters{map[string][]bson.M{}, map[string][]bson.M{}}
	if len(groups) == 0 {
		return result, nil
	}
	var rooms, ids []string
	for _, group := range groups {
		rooms = append(rooms, roomOwner(owner, sub, group.ID))
		ids = append(ids, groupOwner(owner, sub, group.ID))
		if includeLegacy {
			ids = append(ids, group.ID)
		}
	}
	var err error
	result.rooms, err = loadOwnerRosters(ctx, db, "event", rooms)
	if err == nil {
		result.groups, err = loadOwnerRosters(ctx, db, "group", ids)
	}
	return result, err
}

func loadOwnerRosters(ctx context.Context, db *mongo.Database, kind string, ids []string) (map[string][]bson.M, error) {
	return ownerRosterFields(ctx, db, kind, ids, bson.M{"ownerId": 1, "userId": 1, "status": 1, "organizerOnly": 1, "role": 1, "actionAtIso": 1})
}
func ownerRosterFields(ctx context.Context, db *mongo.Database, kind string, ids []string, fields bson.M) (map[string][]bson.M, error) {
	result := map[string][]bson.M{}
	if len(ids) == 0 {
		return result, nil
	}
	rows, err := store.Find[bson.M](ctx, db.Collection("activityMembers"), bson.M{"ownerType": kind, "ownerId": bson.M{"$in": ids}}, options.Find().SetProjection(fields))
	if err != nil {
		return result, err
	}
	for _, m := range rows {
		id := memberText(m, "ownerId")
		result[id] = append(result[id], m)
	}
	return result, nil
}

func groupMembership(g *tournamentGroup, kind, id, viewer string, rows []bson.M) bool {
	accepted, pending := map[string]bool{}, map[string]bool{}
	invited := false
	for _, m := range rows {
		uid := memberText(m, "userId")
		if uid == "" {
			continue
		}
		switch memberStatus(m) {
		case "accepted":
			if m["organizerOnly"] != true {
				accepted[uid] = true
			}
		case "pending":
			pending[uid] = true
		case "I":
			invited = true
		}
	}
	g.MemberOwnerType = kind
	g.MemberOwnerID = id
	g.MembersAccepted = int32(len(accepted))
	g.MembersPending = int32(len(pending))
	g.ViewerAccepted = accepted[viewer]
	return len(accepted) > 0 || len(pending) > 0 || invited
}

func groupMetrics(runtime bson.M, id string) map[string]dto.EventTournamentResourceMetric {
	totals := map[string]dto.EventTournamentResourceMetric{}
	for _, v := range resourceMap(resourceMap(runtime, "groupResourceMetricsByAssetOwnerId"), id) {
		byType, _ := v.(bson.M)
		for key, value := range byType {
			row, ok := value.(bson.M)
			if !ok {
				continue
			}
			m := totals[key]
			m.Accepted += int32(accounts.Count(row["accepted"]))
			m.Pending += int32(accounts.Count(row["pending"]))
			m.CapacityMin += int32(accounts.Count(row["capacityMin"]))
			m.CapacityMax += int32(accounts.Count(row["capacityMax"]))
			totals[key] = m
		}
	}
	for k, m := range totals {
		m.CapacityMax = max(m.CapacityMax, m.CapacityMin)
		totals[k] = m
	}
	return totals
}

func tournamentGroups(ctx context.Context, db *mongo.Database, owner string, event, stage bson.M, viewer string) ([]tournamentGroup, error) {
	if stage == nil {
		return []tournamentGroup{}, nil
	}
	sub := memberText(stage, "id")
	resolved, err := resolveGroups(ctx, db, owner, sub, event, stage)
	if err != nil {
		return nil, err
	}
	rosters, err := loadGroupRosters(ctx, db, owner, sub, resolved.groups, false)
	if err != nil {
		return nil, err
	}
	for i := range resolved.groups {
		g := &resolved.groups[i]
		g.CapacityMax = max(g.CapacityMax, g.CapacityMin)
		room := roomOwner(owner, sub, g.ID)
		if !groupMembership(g, "event", room, viewer, rosters.rooms[room]) {
			id := groupOwner(owner, sub, g.ID)
			groupMembership(g, "group", id, viewer, rosters.groups[id])
		}
		g.ResourceMetricsByType = groupMetrics(resolved.runtime, g.ID)
	}
	return resolved.groups, nil
}

func tournamentState(ctx context.Context, db *mongo.Database, owner string, event bson.M, actor, viewer string) (dto.EventTournamentGroupsState, error) {
	result := dto.EventTournamentGroupsState{EventID: owner, Title: memberText(event, "title"), Subtitle: memberText(event, "subtitle"), CanManage: canManageGroups(event, actor), Stages: []dto.EventTournamentStage{}}
	stages, _ := event["subEvents"].(bson.A)
	for i, v := range stages {
		stage, _ := v.(bson.M)
		if !document.IsTournamentStage(stage) || accounts.Count(stage["capacityMax"]) == 0 && !document.HasLeaderboard(stage) {
			continue
		}
		groups, err := tournamentGroups(ctx, db, owner, event, stage, viewer)
		if err != nil {
			return result, err
		}
		result.Stages = append(result.Stages, dto.EventTournamentStage{SubEventID: memberText(stage, "id"), Title: memberText(stage, "name"), Description: memberText(stage, "description"), Location: memberText(stage, "location"), StartAt: memberText(stage, "startAt"), EndAt: memberText(stage, "endAt"), StageNumber: int32(i + 1), StageStatus: memberText(stage, "stageStatus"), LeaderboardType: leaderboardMode(memberText(stage, "tournamentLeaderboardType")), AdvancePerGroup: int32(accounts.Count(stage["tournamentAdvancePerGroup"])), Groups: groups})
	}
	return result, nil
}

func TournamentGroups(ctx context.Context, db *mongo.Database, eventID, actor, viewer string) (dto.EventTournamentGroupsState, error) {
	event, err := tournamentEvent(ctx, db, eventID)
	if err != nil {
		return dto.EventTournamentGroupsState{}, err
	}
	return tournamentState(ctx, db, eventID, event, actor, viewer)
}

func TournamentStageGroups(ctx context.Context, db *mongo.Database, eventID, slot, sub, viewer string) ([]tournamentGroup, error) {
	owner := cmp.Or(slot, eventID)
	if owner == "" || sub == "" {
		return []tournamentGroup{}, nil
	}
	event, err := tournamentEvent(ctx, db, owner)
	if err != nil {
		return nil, err
	}
	stage := tournamentStage(event, sub)
	if stage == nil && slot != "" {
		event, err = tournamentEvent(ctx, db, eventID)
		if err != nil {
			return nil, err
		}
		stage = tournamentStage(event, sub)
	}
	return tournamentGroups(ctx, db, owner, event, stage, viewer)
}

func manualGroupID(runtime string, rows []bson.M) string {
	used := map[string]bool{}
	for _, row := range rows {
		used[memberText(row, "groupId")] = true
	}
	for i := len(rows) + 1; ; i++ {
		id := runtime + ":manual-group:" + strconv.Itoa(i)
		if !used[id] {
			return id
		}
	}
}

func matchesGroupOwner(eventID, owner string, parent, event bson.M) bool {
	if eventID == "" || eventID == owner {
		return true
	}
	if event == nil {
		return strings.HasPrefix(owner, eventID+":slot:")
	}
	return memberText(event, "parentEventId") == eventID && parent["workspaceGroupId"] == event["workspaceGroupId"]
}

func (s stageGroups) saveCount(ctx context.Context, db *mongo.Database, owner, sub, actor string) (string, int) {
	now := util.ISO(time.Now())
	patch := bson.M{"ownerId": owner, "subEventId": sub, "groupsCount": int32(len(s.groups)), "updatedUser": actor, "updatedDate": now}
	stageMetadata(patch, s.runtime, owner, sub, actor, now)
	return saveStageRecord(ctx, db.Collection("activitySubEventStageRuntime"), s.runtime, patch)
}

func nonnegativeScore(v *int32) int32 {
	if v == nil {
		return 0
	}
	return max(0, *v)
}

func ChangeTournamentGroup(ctx context.Context, db *mongo.Database, actor string, req dto.EventTournamentGroupUpsertRequest, remove bool, w EventLifecycleWork) (dto.EventTournamentGroupsState, int) {
	var empty dto.EventTournamentGroupsState
	id, slot, sub := strings.TrimSpace(req.EventID), strings.TrimSpace(req.SlotID), strings.TrimSpace(req.SubEventID)
	owner := cmp.Or(slot, id)
	gid, name := strings.TrimSpace(req.GroupID), strings.TrimSpace(req.Name)
	if owner == "" || sub == "" || actor == "" || remove && gid == "" || !remove && name == "" {
		result, err := TournamentGroups(ctx, db, owner, actor, actor)
		if err != nil {
			return empty, 503
		}
		return result, 200
	}
	event, err := tournamentEvent(ctx, db, owner)
	if err != nil {
		return empty, 503
	}
	parent := event
	if id != "" && id != owner {
		other, err := tournamentEvent(ctx, db, id)
		if err != nil {
			return empty, 503
		}
		if other != nil {
			parent = other
		}
	}
	if !canManageGroups(parent, actor) || !matchesGroupOwner(id, owner, parent, event) {
		return empty, 403
	}
	if event == nil {
		event = parent
	}
	stage := tournamentStage(event, sub)
	resolved, err := resolveGroups(ctx, db, owner, sub, event, stage)
	if err != nil {
		return empty, 503
	}
	runtime, code := resolved.saveCount(ctx, db, owner, sub, actor)
	if code != 200 {
		return empty, code
	}
	create := !remove && gid == ""
	if create {
		gid = manualGroupID(runtime, resolved.manual)
	}
	coll := db.Collection("activitySubEventGroups")
	key := bson.M{"ownerId": runtime, "groupId": gid}
	now := util.ISO(time.Now())
	patch := bson.M{"updatedUser": actor, "updatedDate": now}
	changed := true
	if remove {
		patch["status"] = "D"
		result, err := coll.UpdateOne(ctx, key, bson.M{"$set": patch})
		if err != nil {
			return empty, 503
		}
		changed = result.MatchedCount > 0
	} else {
		old, err := store.One[bson.M](coll.FindOne(ctx, key))
		if err != nil {
			return empty, 503
		}
		var prev bson.M
		if old != nil {
			prev = *old
			if create && prev["status"] != "D" {
				return empty, 409
			}
		}
		lower := nonnegativeScore(req.CapacityMin)
		patch["ownerId"], patch["groupId"], patch["name"] = runtime, gid, name
		patch["capacityMin"], patch["capacityMax"] = lower, max(lower, nonnegativeScore(req.CapacityMax))
		stageMetadata(patch, prev, runtime, gid, actor, now)
		if _, code := saveStageRecord(ctx, coll, prev, patch); code != 200 {
			return empty, code
		}
	}
	resolved, err = resolveGroups(ctx, db, owner, sub, event, stage)
	if err != nil {
		return empty, 503
	}
	if _, code = resolved.saveCount(ctx, db, owner, sub, actor); code != 200 {
		return empty, code
	}
	if changed && w.Enqueue(ctx, db, owner, actor) != nil {
		return empty, 503
	}
	result, err := tournamentState(ctx, db, owner, event, actor, actor)
	if err != nil {
		return empty, 503
	}
	return result, 200
}

type rankingPlayer = dto.EventLeaderboardMember
type rankingGroup = dto.EventLeaderboardGroup
type scoreStanding = dto.EventLeaderboardScoreStandingRow
type fifaStanding = dto.EventLeaderboardFifaStandingRow

type playerState struct{ name, state string }
type playerStates map[string]playerState

func (s playerStates) state(id, group string) string {
	if group != "" && strings.HasPrefix(id, group+"-member-") {
		return "V"
	}
	return cmp.Or(s[id].state, "A")
}

func (r groupRosters) leaderboardMembers(ctx context.Context, db *mongo.Database, user bson.M, owner, sub string, groups []tournamentGroup, view boardView) (map[string][]bson.M, map[string]bson.M, error) {
	selected := map[string][]bson.M{}
	var eligible map[string]bool
	ids := []string{}
	for _, g := range groups {
		room := roomOwner(owner, sub, g.ID)
		members := r.rooms[room]
		if len(members) > 0 {
			if view == viewerBoard {
				allowed, err := memberAccess(ctx, db, user, room, owner, sub, false)
				if err != nil {
					return nil, nil, err
				}
				if !allowed {
					continue
				}
			}
		} else {
			members = r.groups[groupOwner(owner, sub, g.ID)]
			// Even a removed member establishes the canonical history for this owner.
			if len(members) == 0 {
				members = r.groups[g.ID]
				if view != viewerBoard && len(members) > 0 {
					if eligible == nil {
						ids, err := stageEventMembers(ctx, db, owner)
						if err != nil {
							return nil, nil, err
						}
						eligible = map[string]bool{}
						for _, id := range ids {
							eligible[id] = true
						}
					}
					members = slices.DeleteFunc(members, func(row bson.M) bool { return !eligible[memberText(row, "userId")] })
				}
			}
		}
		selected[g.ID] = members
		if view == audienceOnly {
			continue
		}
		for _, m := range members {
			ids = append(ids, memberText(m, "userId"))
		}
	}
	users := map[string]bson.M{}
	if len(ids) > 0 {
		rows, err := store.Find[bson.M](ctx, db.Collection("users"), bson.M{"userId": bson.M{"$in": util.DistinctIDs(ids)}}, options.Find().SetProjection(bson.M{"userId": 1, "name": 1, "initials": 1, "images": 1}))
		if err != nil {
			return nil, nil, err
		}
		for _, u := range rows {
			id := memberText(u, "userId")
			if users[id] == nil {
				users[id] = u
			}
		}
	}
	return selected, users, nil
}

func rankingPlayers(rows []bson.M, users map[string]bson.M) ([]rankingPlayer, playerStates) {
	states := playerStates{}
	accepted := []bson.M{}
	for _, m := range rows {
		uid := memberText(m, "userId")
		if uid == "" {
			continue
		}
		state := "A"
		switch memberStatus(m) {
		case "accepted":
			accepted = append(accepted, m)
		case "disqualified":
			state = "DQ"
		case "removed":
			state = "R"
		}
		states[uid] = playerState{cmp.Or(memberText(users[uid], "name"), uid), state}
	}
	isManager := func(m bson.M) bool { return m["role"] == "Admin" || m["role"] == "Manager" }
	slices.SortStableFunc(accepted, func(a, b bson.M) int {
		if isManager(a) != isManager(b) {
			if isManager(a) {
				return -1
			}
			return 1
		}
		if n := strings.Compare(memberText(b, "actionAtIso"), memberText(a, "actionAtIso")); n != 0 {
			return n
		}
		return strings.Compare(memberText(a, "userId"), memberText(b, "userId"))
	})
	players := []rankingPlayer{}
	seen := map[string]bool{}
	for _, m := range accepted {
		id := memberText(m, "userId")
		if seen[id] {
			continue
		}
		seen[id] = true
		u := users[id]
		p := rankingPlayer{MemberID: id, MemberName: memberText(u, "name"), Initials: memberText(u, "initials")}
		if u == nil {
			p.MemberName = id
			p.Initials = util.Initials(id)
		}
		if images := accounts.ProfileStrings(u["images"]); len(images) > 0 && images[0] != "" {
			p.AvatarURL = &images[0]
		}
		players = append(players, p)
	}
	return players, states
}

func fillSeats(players []rankingPlayer, group string, capacity int32, entries []bson.M) []rankingPlayer {
	players = slices.Clone(players)
	seen := map[string]bool{}
	for _, p := range players {
		seen[p.MemberID] = true
	}
	add := func(id string) {
		if id == "" || seen[id] {
			return
		}
		name := id
		if gen.Placeholder(group, id) {
			name = "-----"
		}
		players = append(players, rankingPlayer{MemberID: id, MemberName: name})
		seen[id] = true
	}
	for _, e := range entries {
		for _, key := range []string{"memberId", "homeMemberId", "awayMemberId"} {
			add(memberText(e, key))
		}
	}
	for i := 1; len(players) < max(2, int(capacity)); i++ {
		add(group + "-member-" + strconv.Itoa(i))
	}
	return players
}

func signedScore(v any) int32 {
	switch n := v.(type) {
	case int32:
		return n
	case int64:
		return int32(n)
	case float64:
		return int32(n)
	case int:
		return int32(n)
	}
	return 0
}

func loadScores(group *rankingGroup, entries []bson.M) {
	group.ScoreEntries = []dto.EventLeaderboardScoreEntry{}
	group.FifaMatches = []dto.EventLeaderboardFifaMatch{}
	for _, e := range entries {
		var ms int64
		if t := util.ParseExactInstant(memberText(e, "createdAtIso")); t != nil {
			ms = t.UnixMilli()
		}
		switch memberText(e, "entryType") {
		case "score":
			group.ScoreEntries = append(group.ScoreEntries, dto.EventLeaderboardScoreEntry{ID: memberID(e), MemberID: memberText(e, "memberId"), Value: signedScore(e["scoreValue"]), Note: memberText(e, "note"), CreatedAtMs: ms})
		case "fifa":
			group.FifaMatches = append(group.FifaMatches, dto.EventLeaderboardFifaMatch{ID: memberID(e), HomeMemberID: memberText(e, "homeMemberId"), AwayMemberID: memberText(e, "awayMemberId"), HomeScore: signedScore(e["homeScore"]), AwayScore: signedScore(e["awayScore"]), Note: memberText(e, "note"), CreatedAtMs: ms})
		}
	}
	slices.SortStableFunc(group.ScoreEntries, func(a, b dto.EventLeaderboardScoreEntry) int { return cmp.Compare(b.CreatedAtMs, a.CreatedAtMs) })
	slices.SortStableFunc(group.FifaMatches, func(a, b dto.EventLeaderboardFifaMatch) int { return cmp.Compare(b.CreatedAtMs, a.CreatedAtMs) })
}

// Keep former players' history visible without letting their entries create a new contender.
func appendFormerPlayers(g *rankingGroup, states playerStates) {
	scores, matches := map[string]int{}, map[string]int{}
	for i := range g.ScoreRows {
		row := &g.ScoreRows[i]
		id := row.MemberID
		row.MemberName = cmp.Or(states[id].name, row.MemberName)
		row.ParticipantState = states.state(id, g.GroupID)
		scores[id] = i
	}
	for i := range g.FifaRows {
		row := &g.FifaRows[i]
		id := row.MemberID
		row.MemberName = cmp.Or(states[id].name, row.MemberName)
		row.ParticipantState = states.state(id, g.GroupID)
		matches[id] = i
	}
	rankedScores, rankedMatches := len(scores), len(matches)
	for _, entry := range g.ScoreEntries {
		id := entry.MemberID
		state := states.state(id, "")
		if state == "A" {
			continue
		}
		idx, ok := scores[id]
		if !ok {
			idx = len(g.ScoreRows)
			scores[id] = idx
			g.ScoreRows = append(g.ScoreRows, scoreStanding{MemberID: id, MemberName: states[id].name, ParticipantState: state})
		}
		if idx >= rankedScores {
			g.ScoreRows[idx].Total += entry.Value
			g.ScoreRows[idx].Updates++
		}
	}
	record := func(id string, goals, against int32) {
		state := states.state(id, "")
		if state == "A" {
			return
		}
		idx, ok := matches[id]
		if !ok {
			idx = len(g.FifaRows)
			matches[id] = idx
			g.FifaRows = append(g.FifaRows, fifaStanding{MemberID: id, MemberName: states[id].name, ParticipantState: state})
		}
		if idx >= rankedMatches {
			gen.RecordMatch(&g.FifaRows[idx], goals, against)
		}
	}
	for _, m := range g.FifaMatches {
		record(m.HomeMemberID, m.HomeScore, m.AwayScore)
		record(m.AwayMemberID, m.AwayScore, m.HomeScore)
	}
}

func positionStandings(g *rankingGroup) {
	slices.SortStableFunc(g.ScoreRows, func(a, b scoreStanding) int {
		if c := strings.Compare(a.ParticipantState, b.ParticipantState); c != 0 {
			return c
		}
		return gen.CompareScore(a, b)
	})
	slices.SortStableFunc(g.FifaRows, func(a, b fifaStanding) int {
		if c := strings.Compare(a.ParticipantState, b.ParticipantState); c != 0 {
			return c
		}
		return gen.CompareFifa(a, b)
	})
	label := func(state string, i int) string {
		if state == "A" {
			return strconv.Itoa(i + 1)
		}
		return state
	}
	for i := range g.ScoreRows {
		g.ScoreRows[i].PositionLabel = label(g.ScoreRows[i].ParticipantState, i)
	}
	for i := range g.FifaRows {
		g.FifaRows[i].PositionLabel = label(g.FifaRows[i].ParticipantState, i)
	}
}

type boardView uint8

const (
	viewerBoard boardView = iota
	tournamentBoard
	audienceOnly
)

func stageEventMembers(ctx context.Context, db *mongo.Database, owner string) ([]string, error) {
	rows, err := loadOwnerRosters(ctx, db, "event", []string{owner})
	if err != nil {
		return nil, err
	}
	var ids []string
	for _, m := range rows[owner] {
		if memberStatus(m) == "accepted" {
			ids = append(ids, memberText(m, "userId"))
		}
	}
	return util.DistinctIDs(ids), nil
}

func Leaderboard(ctx context.Context, db *mongo.Database, user bson.M, owner, sub string) (dto.EventLeaderboardState, error) {
	return readLeaderboard(ctx, db, user, owner, sub, viewerBoard)
}

func readLeaderboard(ctx context.Context, db *mongo.Database, user bson.M, owner, sub string, view boardView) (dto.EventLeaderboardState, error) {
	result := dto.EventLeaderboardState{EventID: owner, SubEventID: sub, LeaderboardType: "Score", Groups: []rankingGroup{}}
	if owner == "" || sub == "" {
		return result, nil
	}
	event, err := tournamentEvent(ctx, db, AuthorizationEventID(owner, ""))
	if err != nil {
		return result, err
	}
	stage := tournamentStage(event, sub)
	if stage == nil {
		return result, nil
	}
	result.Title = memberText(stage, "name")
	result.LeaderboardType = leaderboardMode(memberText(stage, "tournamentLeaderboardType"))
	resolved, err := resolveGroups(ctx, db, owner, sub, event, stage)
	if err != nil || len(resolved.groups) == 0 {
		return result, err
	}
	var entries []bson.M
	if view != audienceOnly {
		entries, err = store.Find[bson.M](ctx, db.Collection("eventLeaderboardEntries"), bson.M{"eventId": owner, "subEventId": sub})
	}
	if err != nil {
		return result, err
	}
	byID := map[string][]bson.M{}
	for _, e := range entries {
		id := memberText(e, "groupId")
		byID[id] = append(byID[id], e)
	}
	rosters, err := loadGroupRosters(ctx, db, owner, sub, resolved.groups, true)
	if err != nil {
		return result, err
	}
	members, profiles, err := rosters.leaderboardMembers(ctx, db, user, owner, sub, resolved.groups, view)
	if err != nil {
		return result, err
	}
	if view == tournamentBoard && !slices.ContainsFunc(resolved.groups, func(group tournamentGroup) bool { return len(members[group.ID]) != 0 }) {
		return result, nil
	}
	for _, group := range resolved.groups {
		id := group.ID
		g := rankingGroup{GroupID: id, Title: group.Name, AdvancePerGroup: int32(accounts.Count(stage["tournamentAdvancePerGroup"]))}
		accepted, states := rankingPlayers(members[id], profiles)
		g.Members = accepted
		if view == viewerBoard {
			g.Members = fillSeats(accepted, id, group.CapacityMax, byID[id])
		}
		if view == audienceOnly {
			if len(members[id]) > 0 {
				result.Groups = append(result.Groups, g)
			}
			continue
		}
		g.MemberCount = int32(len(g.Members))
		loadScores(&g, byID[id])
		gen.Generate(&g, fillSeats(accepted, id, group.CapacityMax, nil), result.LeaderboardType)
		g.AdvancingMemberIDs = slices.DeleteFunc(g.AdvancingMemberIDs, func(uid string) bool { return states.state(uid, id) != "A" })
		if view == tournamentBoard {
			eligible := make(map[string]bool, len(accepted))
			for _, m := range accepted {
				eligible[m.MemberID] = true
			}
			g.AdvancingMemberIDs = slices.DeleteFunc(g.AdvancingMemberIDs, func(uid string) bool { return !eligible[uid] })
		}
		appendFormerPlayers(&g, states)
		positionStandings(&g)
		result.Groups = append(result.Groups, g)
	}
	return result, nil
}

func UpsertLeaderboardEntry(ctx context.Context, db *mongo.Database, user bson.M, req dto.EventLeaderboardEntryUpsertRequest, w EventLifecycleWork) (dto.EventLeaderboardState, int) {
	var empty dto.EventLeaderboardState
	actor, owner, sub, gid := strings.TrimSpace(req.ActorUserID), strings.TrimSpace(req.EventID), strings.TrimSpace(req.SubEventID), strings.TrimSpace(req.GroupID)
	if actor == "" || actor != memberText(user, "userId") {
		return empty, 403
	}
	// The HTTP policy applies to the requested occurrence and the service also checks its definition.
	for _, id := range util.DistinctIDs([]string{owner, AuthorizationEventID(owner, "")}) {
		allowed, err := access.EventMemberAllowed(ctx, db, "event.leaderboard.entry.submit", id, user)
		if err != nil {
			return empty, 503
		}
		if !allowed {
			return empty, 403
		}
	}
	if owner == "" {
		return empty, 403
	}
	read := func() (dto.EventLeaderboardState, int) {
		result, err := Leaderboard(ctx, db, user, owner, sub)
		if err != nil {
			return empty, 503
		}
		return result, 200
	}
	if sub == "" || gid == "" {
		return read()
	}
	coll := db.Collection("eventLeaderboardEntries")
	now := util.ISO(time.Now())
	entry := bson.M{"eventId": owner, "subEventId": sub, "groupId": gid}
	var current bson.M
	if leaderboardMode(req.Mode) == "Fifa" {
		home, away := strings.TrimSpace(req.HomeMemberID), strings.TrimSpace(req.AwayMemberID)
		if home == "" || away == "" || home == away {
			return read()
		}
		key := home + ":" + away
		if algorithm.CompareIDs(home, away) > 0 {
			key = away + ":" + home
		}
		entry["entryType"], entry["pairKey"] = "fifa", key
		prev, err := store.One[bson.M](coll.FindOne(ctx, entry))
		if err != nil {
			return empty, 503
		}
		if prev != nil {
			current = *prev
		}
		entry["homeMemberId"], entry["awayMemberId"] = home, away
		entry["homeScore"], entry["awayScore"] = nonnegativeScore(req.HomeScore), nonnegativeScore(req.AwayScore)
	} else {
		id := strings.TrimSpace(req.MemberID)
		if id == "" || req.ScoreValue == nil {
			return read()
		}
		entry["entryType"], entry["memberId"], entry["scoreValue"] = "score", id, *req.ScoreValue
	}
	if memberText(current, "syncKey") == "" {
		entry["syncKey"] = util.UUID()
	}
	entry["note"], entry["createdAtIso"], entry["createdUser"] = strings.TrimSpace(req.Note), now, actor
	entry["updatedDate"], entry["updatedUser"] = now, actor
	if _, code := saveStageRecord(ctx, coll, current, entry); code != 200 {
		return empty, code
	}
	if w.Enqueue(ctx, db, owner, actor) != nil {
		return empty, 503
	}
	return read()
}
