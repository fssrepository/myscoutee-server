package service

import (
	"cmp"
	"context"
	"fmt"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	notify "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/api"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	affinity "github.com/fssrepository/myscoutee-server/go/domain/affinity/api"
	"github.com/fssrepository/myscoutee-server/go/domain/events/algorithm"
	"github.com/fssrepository/myscoutee-server/go/domain/events/algorithm/gen"
	"github.com/fssrepository/myscoutee-server/go/domain/events/document"
	"github.com/fssrepository/myscoutee-server/go/domain/events/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/events/mapper"
	groups "github.com/fssrepository/myscoutee-server/go/domain/groups/api"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"slices"
	"strconv"
	"strings"
	"time"
)

type groupMode int

const (
	publicGroupMode groupMode = iota
	tournamentGroupMode
	scoreGroupMode
)

type stagePool struct {
	event              bson.M
	stages             []bson.M
	accepted, existing []string
	scores             map[string]dto.EventLeaderboardState
}

func stageParticipants(state dto.EventLeaderboardState) []string {
	var ids []string
	for _, g := range state.Groups {
		for _, m := range g.Members {
			ids = append(ids, m.MemberID)
		}
	}
	return util.DistinctIDs(ids)
}

func advancingParticipants(state dto.EventLeaderboardState) []string {
	var ids []string
	for _, g := range state.Groups {
		ids = append(ids, g.AdvancingMemberIDs...)
	}
	return util.DistinctIDs(ids)
}

func stageCandidates(ctx context.Context, db *mongo.Database, user, event bson.M, rows []bson.M, states stageRuntimes, mode groupMode) (stagePool, error) {
	id := memberText(event, "sourceId")
	pool := stagePool{event: event, scores: map[string]dto.EventLeaderboardState{}}
	items, err := mapper.RuntimeStages(event)
	if err != nil || len(items) == 0 {
		return pool, err
	}
	states.apply(id, items)
	pool.accepted, _ = orderedMemberIDs(rows, event, nil)
	for _, v := range items {
		stage, ok := v.(bson.M)
		if !ok {
			continue
		}
		pool.stages = append(pool.stages, stage)
	}
	if mode == scoreGroupMode {
		found := false
		for i := 1; i < len(pool.stages); i++ {
			if advancementStage(pool.stages[i-1], pool.stages[i]) {
				found = true
				break
			}
		}
		if !found {
			return stagePool{}, nil
		}
	}
	for _, stage := range pool.stages {
		sub := memberText(stage, "id")
		if sub == "" || !scheduledTournamentStage(stage) {
			continue
		}
		state, err := readLeaderboard(ctx, db, nil, id, sub, tournamentBoard)
		if err != nil {
			return pool, err
		}
		pool.scores[sub] = state
		pool.existing = append(pool.existing, stageParticipants(state)...)
	}
	pool.existing = util.DistinctIDs(pool.existing)
	return pool, nil
}

// Each tournament stage has its own roster. A later round uses the previous
// standings, including advancing players who have since left the parent event.
func (p stagePool) eligible(index int) []string {
	stage := p.stages[index]
	if document.StageStatus(stage) != "A" {
		return nil
	}
	if index > 0 {
		prev := p.stages[index-1]
		if document.StageStatus(prev) != "F" {
			return nil
		}
		if scheduledTournamentStage(prev) && scheduledTournamentStage(stage) {
			return advancingParticipants(p.scores[memberText(prev, "id")])
		}
	}
	return p.accepted
}

func assignmentTargets(ctx context.Context, db *mongo.Database, event, stage bson.M, rooms, anchors bool) ([]gen.GroupTarget, error) {
	id, sub := memberText(event, "sourceId"), memberText(stage, "id")
	definitions, err := generatedGroups(ctx, db, event, stage)
	if err != nil || len(definitions) == 0 {
		return nil, err
	}
	owner, kind := groupOwner, "group"
	if rooms {
		owner, kind = roomOwner, "event"
	}
	targets := make([]gen.GroupTarget, 0, len(definitions))
	ids := make([]string, 0, len(definitions))
	for _, g := range definitions {
		lo, hi := int(g.CapacityMin), int(g.CapacityMax)
		if lo <= 0 {
			lo = accounts.Count(stage["tournamentGroupCapacityMin"])
		}
		if hi <= 0 {
			hi = accounts.Count(stage["tournamentGroupCapacityMax"])
		}
		if g.ID == "" || lo <= 0 || hi <= 0 {
			return nil, nil
		}
		key := owner(id, sub, g.ID)
		ids = append(ids, key)
		targets = append(targets, gen.GroupTarget{GroupID: g.ID, OwnerID: key, Range: algorithm.GroupRange{Min: min(lo, hi), Max: max(lo, hi)}, Ordinal: len(targets) + 1})
	}
	if anchors {
		rows, err := loadOwnerRosters(ctx, db, kind, ids)
		if err != nil {
			return nil, err
		}
		for i, t := range targets {
			targets[i].Locked, _ = orderedMemberIDs(rows[t.OwnerID], nil, nil)
		}
	}
	return targets, nil
}

type stageBatch struct {
	pools    []stagePool
	planners map[string]algorithm.StableGroupPlanner
	kinds    map[string]string
	disabled map[string]bool
}

func (b stageBatch) planner(p stagePool) (algorithm.StableGroupPlanner, map[string]string) {
	if b.disabled[memberText(p.event, "workspaceGroupId")] {
		return algorithm.NewPlanner(&affinity.GraphSnapshot{Users: append(slices.Clone(p.accepted), p.existing...)}), nil
	}
	if campaign := memberText(p.event, "campaignId"); campaign != "" {
		return b.planners[campaign], nil
	}
	return b.planners[""], b.kinds
}

func (s EventScheduler) loadStages(ctx context.Context, outbox jobs.Outbox, user, filter bson.M, mode groupMode) (stageBatch, error) {
	publicOnly := mode == publicGroupMode
	db := outbox.DB
	batch := stageBatch{planners: map[string]algorithm.StableGroupPlanner{}, kinds: map[string]string{}, disabled: map[string]bool{}}
	events, err := schedulerEvents(ctx, db, filter, true)
	if err != nil || len(events) == 0 {
		return batch, err
	}
	var spaces, ids []string
	for _, event := range events {
		spaces = append(spaces, memberText(event, "workspaceGroupId"))
		if StoredStatus(event) == "A" {
			ids = append(ids, memberText(event, "sourceId"))
		}
	}
	directory, err := outbox.Routing.Workspaces(ctx, db, util.DistinctIDs(spaces))
	if err != nil {
		return batch, err
	}
	states, err := loadStageRuntimes(ctx, db, ids)
	if err != nil {
		return batch, err
	}
	rosters, err := loadOwnerRosters(ctx, db, "event", ids)
	if err != nil {
		return batch, err
	}
	var required, campaigns []string
	public := map[string]bool{}
	global := false
	for _, event := range events {
		space := memberText(event, "workspaceGroupId")
		base := directory[space].BaseID
		if StoredStatus(event) != "A" || publicOnly && base != "" {
			continue
		}
		id := memberText(event, "sourceId")
		pool, err := stageCandidates(ctx, db, user, event, rosters[id], states, mode)
		if err != nil {
			return batch, err
		}
		if len(pool.stages) == 0 || mode != scoreGroupMode && len(pool.accepted) < 2 && len(pool.existing) == 0 {
			continue
		}
		batch.disabled[space] = space != groups.BaseIDs[1] && base == groups.BaseIDs[1]
		if !batch.disabled[space] {
			if campaign := memberText(event, "campaignId"); campaign != "" {
				campaigns = append(campaigns, campaign)
			} else {
				global = true
			}
		}
		for _, uid := range pool.existing {
			public[uid] = true
		}
		required = append(required, pool.accepted...)
		required = append(required, pool.existing...)
		batch.pools = append(batch.pools, pool)
	}
	required = util.DistinctIDs(required)
	if len(required) == 0 {
		return batch, nil
	}
	if global || publicOnly {
		profiles, err := store.Find[bson.M](ctx, db.Collection("users"), bson.M{"userId": bson.M{"$in": required}}, options.Find().SetProjection(bson.M{"userId": 1, "gender": 1, "profileStatus": 1}))
		if err != nil {
			return batch, err
		}
		for _, u := range profiles {
			uid := memberText(u, "userId")
			batch.kinds[uid] = memberText(u, "gender")
			if strings.EqualFold(memberText(u, "profileStatus"), "public") {
				public[uid] = true
			}
		}
	}
	if publicOnly {
		exclude := func(id string) bool { return !public[id] }
		required = slices.DeleteFunc(required, exclude)
		for i, p := range batch.pools {
			batch.pools[i].accepted = slices.DeleteFunc(p.accepted, exclude)
		}
		if len(required) == 0 {
			batch.pools = nil
			return batch, nil
		}
	}
	if global {
		graph, err := s.Graph(ctx, db, required)
		if err != nil {
			return batch, err
		}
		batch.planners[""] = algorithm.NewPlanner(graph)
	}
	campaigns = util.DistinctIDs(campaigns)
	if len(campaigns) > 0 {
		graphs, err := s.Campaigns(ctx, db, campaigns)
		if err != nil {
			return batch, err
		}
		for _, key := range campaigns {
			snapshot := affinity.GraphSnapshot{Users: required}
			if graph := graphs[key]; graph != nil {
				snapshot.Edges = graph.Edges
			}
			batch.planners[key] = algorithm.NewPlanner(&snapshot)
		}
	}
	return batch, nil
}

func (a RoomAssignment) notification(parent bson.M, scope string) notify.NotificationIntent {
	id, title, kind := memberText(a.Room, "sourceId"), memberText(a.Room, "title"), memberText(a.Room, "eventType")
	parentTitle := cmp.Or(memberText(parent, "title"), "your event")
	prefix := "Your system-generated room for "
	if kind == "tournament-room" {
		prefix = "Your tournament group for "
	}
	ids := slices.Clone(a.Members)
	slices.SortFunc(ids, algorithm.CompareIDs)
	return notify.NotificationIntent{Type: "event-random-groups", EntityType: "event", EntityID: id, RecipientScope: "random-room-participants", RecipientUserIDs: ids,
		Title: title + " is ready", Body: prefix + parentTitle + " is ready.", ClickURL: "/game", IconURL: memberText(a.Room, "imageUrl"), Tag: "event-random-room-" + id,
		Payload: map[string]string{"eventId": id, "eventTitle": title, "eventScope": kind, "parentEventId": memberText(parent, "sourceId"), "parentEventTitle": parentTitle, "assignmentScope": scope, "assignmentFingerprint": userFingerprint(ids), "senderName": roomSender}, CreatedUser: "scheduler"}
}

type RoomChatSync func(context.Context, RoomAssignment, string, string) int

// Return the pending notices so the caller can enqueue the start notification
// after the chats exist and before the first room assignment is announced.
func (s EventScheduler) GenerateRandomPlans(ctx context.Context, outbox jobs.Outbox, user, filter bson.M, tournament bool, syncChat RoomChatSync) ([]notify.NotificationIntent, int) {
	return s.generateRandomPlans(ctx, outbox, user, filter, tournament, syncChat, nil)
}

type groupTotals struct {
	plans int
	users map[string]bool
}

func (s EventScheduler) generateRandomPlans(ctx context.Context, outbox jobs.Outbox, user, filter bson.M, tournament bool, syncChat RoomChatSync, totals *groupTotals) ([]notify.NotificationIntent, int) {
	mode := publicGroupMode
	if tournament {
		mode = tournamentGroupMode
	}
	batch, err := s.loadStages(ctx, outbox, user, filter, mode)
	if err != nil {
		return nil, 503
	}
	db := outbox.DB
	var notices []notify.NotificationIntent
	for _, p := range batch.pools {
		if len(p.accepted) < 2 && len(p.existing) == 0 {
			continue
		}
		planner, kinds := batch.planner(p)
		for i, stage := range p.stages {
			sub := memberText(stage, "id")
			users := p.eligible(i)
			if sub == "" || len(users) == 0 {
				continue
			}
			targets, err := assignmentTargets(ctx, db, p.event, stage, true, true)
			if err != nil {
				return nil, 503
			}
			plans, ok := gen.GenerateTargets(planner, users, targets, kinds, tournament)
			if !ok {
				return nil, 500
			}
			scope := "random:" + memberText(p.event, "sourceId") + ":" + sub
			for _, plan := range plans {
				a, code := s.MaterializeRoom(ctx, db, p.event, plan, tournament)
				if code != 200 {
					return nil, code
				}
				body, kind := a.Welcome(p.event)
				if code = syncChat(ctx, a, body, kind); code != 200 {
					return nil, code
				}
				if err = recordPlanMarker(ctx, db, "random", "random-room-members", plan.Target.OwnerID, scope, a.Members); err != nil {
					return nil, 503
				}
				if totals != nil {
					totals.plans++
					for _, member := range a.Members {
						if id := strings.TrimSpace(member); id != "" {
							totals.users[id] = true
						}
					}
				}
				if a.Changed && len(a.Members) > 0 {
					notices = append(notices, a.notification(p.event, scope))
				}
			}
		}
	}
	return notices, 200
}

func advancementStage(current, next bson.M) bool {
	if memberText(current, "id") == "" || memberText(next, "id") == "" || !scheduledTournamentStage(current) || !scheduledTournamentStage(next) || document.StageStatus(current) != "F" {
		return false
	}
	status := document.StageStatus(next)
	return status == "RS" || status == "A" && memberText(next, "stageStatusUpdatedAt") == "" && memberText(next, "stageFinalizedAt") == ""
}

func (p stagePool) outcomeNotice(stage, next bson.M, ids []string, advanced bool) notify.NotificationIntent {
	owner, sub := memberText(p.event, "sourceId"), memberText(stage, "id")
	from, to := cmp.Or(memberText(stage, "name"), "Tournament stage"), cmp.Or(memberText(next, "name"), "the next stage")
	key, tone, scope, position := "not-advanced", "warning", "event-stage-non-advancers", sub
	title, body := "Did not advance from "+from, "You did not advance from "+from+" to "+to+"."
	if advanced {
		key, tone, scope, position = "advanced", "success", "event-stage-advancers", memberText(next, "id")
		title, body = "Advanced to "+to, "You advanced from "+from+" to "+to+"."
	}
	index, total := 0, 0
	for _, s := range p.stages {
		if !scheduledTournamentStage(s) {
			continue
		}
		total++
		if index == 0 && memberText(s, "id") == position {
			index = total
		}
	}
	kind := "event-stage-" + key
	tag := kind + "-" + owner + "-" + sub
	payload := map[string]string{"eventId": owner, "eventTitle": cmp.Or(memberText(p.event, "title"), "your tournament"), "eventScope": "tournament-advancement", "stageTitle": from, "nextStageTitle": to, "senderName": roomSender, "notification_avatar_tone": "stage", "notification_avatar_icon": "emoji_events", "stageIndex": strconv.Itoa(max(1, index)), "stageTotal": strconv.Itoa(max(1, total))}
	if rev := accounts.Count(stage["stageResultRevision"]); rev > 1 {
		payload["stageResultRevision"] = strconv.Itoa(rev)
		tag += "-r" + strconv.Itoa(rev)
	}
	return notify.NotificationIntent{Type: kind, EntityType: "event", EntityID: owner, RecipientScope: scope, RecipientUserIDs: ids, Title: title, Body: body, ClickURL: "/game", IconURL: tournamentImage, Tag: tag, Payload: stageLabels(payload, "stage."+key, tone), CreatedUser: "scheduler"}
}

func (p stagePool) notifyOutcomes(ctx context.Context, outbox jobs.Outbox, stage, next bson.M, advancing []string) (int, error) {
	id, sub := memberText(p.event, "sourceId"), memberText(stage, "id")
	revision := accounts.Count(stage["stageResultRevision"])
	audience := stageParticipants(p.scores[sub])
	if revision <= 0 || len(audience) == 0 {
		return 0, nil
	}
	scope := sub + ":result-revision:" + strconv.Itoa(revision)
	key := planMarkerKey("score", "score-outcome", id, scope)
	sorted := slices.Clone(audience)
	slices.SortFunc(sorted, algorithm.CompareIDs)
	entry, err := store.One[bson.M](outbox.DB.Collection("schedulerPlanMarkers").FindOne(ctx, bson.M{"syncKey": key, "fingerprint": userFingerprint(sorted)}))
	if err != nil || entry != nil {
		return 0, err
	}
	if len(advancing) > 0 {
		if _, err = outbox.Enqueue(ctx, p.outcomeNotice(stage, next, advancing, true)); err != nil {
			return 0, err
		}
	}
	others := map[string]bool{}
	for _, uid := range p.accepted {
		others[uid] = true
	}
	for _, uid := range p.existing {
		others[uid] = true
	}
	for _, uid := range advancing {
		delete(others, uid)
	}
	remaining := slices.DeleteFunc(audience, func(uid string) bool { return !others[uid] })
	if len(remaining) > 0 {
		if _, err = outbox.Enqueue(ctx, p.outcomeNotice(stage, next, remaining, false)); err != nil {
			return 0, err
		}
	}
	return 1, recordPlanMarker(ctx, outbox.DB, "score", "score-outcome", id, scope, sorted)
}

func reconcileScoreGroups(ctx context.Context, db *mongo.Database, event bson.M, scope string, plans []gen.GroupPlan) (int, error) {
	ids := make([]string, 0, len(plans))
	for _, plan := range plans {
		ids = append(ids, plan.Target.OwnerID)
	}
	rows, err := ownerRosterFields(ctx, db, "group", ids, nil)
	if err != nil {
		return 0, err
	}
	now := util.ISO(time.Now())
	changed := 0
	for _, plan := range plans {
		owner := plan.Target.OwnerID
		current := rows[owner]
		if same, _ := exactMembership(current, plan.Members); !same {
			if code := syncAcceptedOwnerMembers(ctx, db, "group", owner, memberText(event, "creatorUserId"), plan.Members, current, now); code != 200 {
				return 0, fmt.Errorf("updating tournament group (%d)", code)
			}
			changed++
		}
		if err = recordPlanMarker(ctx, db, "score", "group-members", plan.Target.GroupID, scope, plan.Members); err != nil {
			return 0, err
		}
	}
	return changed, nil
}

func (s EventScheduler) syncAdvancing(ctx context.Context, outbox jobs.Outbox, scope bson.M) (int, error) {
	filter := bson.M{"workspaceGroupId": scope, "$or": bson.A{bson.M{"subEvents.1": bson.M{"$exists": true}}, bson.M{"subEventDefinitions.1": bson.M{"$exists": true}}}}
	batch, err := s.loadStages(ctx, outbox, nil, filter, scoreGroupMode)
	if err != nil {
		return 0, err
	}
	total := 0
	for _, p := range batch.pools {
		id := memberText(p.event, "sourceId")
		planner, kinds := batch.planner(p)
		for i := 1; i < len(p.stages); i++ {
			stage, next := p.stages[i-1], p.stages[i]
			if !advancementStage(stage, next) {
				continue
			}
			sub, to := memberText(stage, "id"), memberText(next, "id")
			advancing := advancingParticipants(p.scores[sub])
			targets, err := assignmentTargets(ctx, outbox.DB, p.event, next, false, false)
			if err != nil {
				return 0, err
			}
			if len(targets) == 0 && len(advancing) > 0 {
				continue
			}
			plans, ok := gen.GenerateTargets(planner, advancing, targets, kinds, true)
			if !ok {
				return 0, fmt.Errorf("incomplete tournament group assignment")
			}
			changed, err := reconcileScoreGroups(ctx, outbox.DB, p.event, "score:"+id+":"+sub+"->"+to, plans)
			if err != nil {
				return 0, err
			}
			if changed > 0 {
				if err = syncTournamentParent(ctx, outbox.DB, id, to); err != nil {
					return 0, err
				}
			}
			published, err := p.notifyOutcomes(ctx, outbox, stage, next, advancing)
			if err != nil {
				return 0, err
			}
			total += changed + published
		}
	}
	return total, nil
}
