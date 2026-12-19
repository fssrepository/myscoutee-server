package service

import (
	"cmp"
	"context"
	"errors"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	notify "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/api"
	access "github.com/fssrepository/myscoutee-server/go/domain/access/security"
	"github.com/fssrepository/myscoutee-server/go/domain/events/algorithm"
	"github.com/fssrepository/myscoutee-server/go/domain/events/document"
	"github.com/fssrepository/myscoutee-server/go/domain/events/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/events/mapper"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"maps"
	"regexp"
	"slices"
	"strconv"
	"strings"
	"time"
)

type stageTarget struct {
	action, status, reason string
}

func stageActionTarget(request dto.EventStageActionRequest) *stageTarget {
	action := strings.TrimSpace(request.Action)
	var status, reason string
	switch action {
	case "start-tournament":
		status, reason = "A", "tournament-started"
	case "close-stage":
		status, reason = "SR", "stage-closed"
	case "finalize-stage":
		status, reason = "F", "stage-finalized"
	case "reopen-scores":
		status, reason = "SR", "scores-reopened"
	case "suspend-tournament":
		status, reason = "S", "manual-suspension"
	case "resume-tournament":
		status, reason = "SR", "manual-resume"
	default:
		return nil
	}
	return &stageTarget{action, status, cmp.Or(strings.TrimSpace(request.Reason), reason)}
}

func resolveStageIndex(items bson.A, id string, index *int) int {
	id = strings.TrimSpace(id)
	if id != "" {
		for i, v := range items {
			if row, ok := v.(bson.M); ok && memberText(row, "id") == id {
				return i
			}
		}
	}
	if index != nil && *index >= 0 && *index < len(items) {
		return *index
	}
	return -1
}

func canReopenScores(items bson.A, index int) bool {
	for _, v := range items[index+1:] {
		stage, _ := v.(bson.M)
		if !document.IsTournamentStage(stage) || !document.HasLeaderboard(stage) && accounts.Count(stage["capacityMax"]) == 0 {
			continue
		}
		status := document.StageStatus(stage)
		if status != "RS" && !(status == "A" && memberText(stage, "stageStatusUpdatedAt") == "" && memberText(stage, "stageFinalizedAt") == "") {
			return false
		}
	}
	return true
}

func (t *stageTarget) allowed(items bson.A, index int, now int64) bool {
	if index < 0 || index >= len(items) {
		return false
	}
	stage, ok := items[index].(bson.M)
	if !ok {
		return false
	}
	status := document.StageStatus(stage)
	start, end := util.SortableDate(memberText(stage, "startAt")), util.SortableDate(memberText(stage, "endAt"))
	switch t.action {
	case "start-tournament":
		return status == "E" || status == "RS" && start > 0 && start <= now
	case "close-stage":
		return status == "E" || (status == "A" || status == "RS") && end > 0 && end <= now
	case "finalize-stage":
		return status == "SR"
	case "reopen-scores":
		return status == "F" && canReopenScores(items, index)
	case "suspend-tournament":
		return status == "A" && start > 0 && start <= now && now <= end
	case "resume-tournament":
		if end <= 0 || end > now {
			t.status = "A"
		}
		return status == "S"
	}
	return false
}

func (t stageTarget) apply(stage bson.M, actor, now string) {
	revision := accounts.Count(stage["stageResultRevision"])
	finalized := document.StageStatus(stage) == "F"
	if revision == 0 && finalized {
		revision = 1
	}
	stage["stageFinalizedAt"], stage["stageFinalizedByUserId"] = nil, nil
	if t.status == "F" {
		if !finalized {
			revision++
		}
		stage["stageFinalizedAt"], stage["stageFinalizedByUserId"] = now, actor
	}
	stage["stageResultRevision"] = revision
	stage["stageStatus"], stage["stageStatusReason"], stage["stageStatusUpdatedAt"] = t.status, t.reason, now
}

func (t stageTarget) result(owner string, stage bson.M, index int, auto any) bson.M {
	out := bson.M{"sourceId": owner, "subEventId": memberText(stage, "id"), "subEventIndex": index, "action": t.action, "autoInviter": auto, "stageResultRevision": stage["stageResultRevision"], "stageStatus": cmp.Or(memberText(stage, "stageStatus"), "RS")}
	for _, key := range []string{"stageStatusReason", "stageStatusUpdatedAt", "stageFinalizedAt", "stageFinalizedByUserId"} {
		out[key] = memberText(stage, key)
	}
	return out
}

type StageChange struct {
	Parent             *EventAction
	Owner              string
	Index              int
	Items              bson.A
	Target             stageTarget
	Generated, Allowed bool
	Now                string
}

func PrepareStageAction(ctx context.Context, db *mongo.Database, user bson.M, req dto.EventStageActionRequest) (*StageChange, int) {
	id, slot := strings.TrimSpace(req.SourceID), strings.TrimSpace(req.SlotSourceID)
	target := stageActionTarget(req)
	if id == "" || target == nil {
		return nil, 200
	}
	ok, err := access.EventMemberAllowed(ctx, db, "event.stage.action", id, user)
	if err != nil {
		return nil, 503
	}
	if !ok {
		return nil, 403
	}
	a, err := PrepareEventAction(ctx, db, user, id)
	if err != nil {
		return nil, 503
	}
	if a == nil || !a.Admin {
		return nil, 200
	}
	var parent bson.M
	err = db.Collection("events").FindOne(ctx, bson.M{"_id": a.Event["_id"], "workspaceGroupId": user["workspaceGroupId"], "sourceId": id}).Decode(&parent)
	if err == mongo.ErrNoDocuments {
		return nil, 200
	}
	if err != nil {
		return nil, 503
	}
	a.Event = parent
	now := time.Now().UTC()
	var items bson.A
	if slot == "" {
		items, err = mapper.RuntimeStages(parent)
	} else {
		items, err = a.stageSlot(ctx, db, slot, now)
	}
	if err != nil {
		return nil, 503
	}
	index := resolveStageIndex(items, req.SubEventID, req.SubEventIndex)
	if index < 0 {
		return nil, 200
	}
	owner := cmp.Or(slot, id)
	stage, _ := items[index].(bson.M)
	if stage == nil {
		return nil, 200
	}
	if err = applyRuntimeStatus(ctx, db, owner, items); err != nil {
		return nil, 503
	}
	persisted, _ := parent["subEvents"].(bson.A)
	return &StageChange{Parent: a, Owner: owner, Index: index, Items: items, Generated: slot != "" || len(persisted) == 0, Allowed: target.allowed(items, index, now.UnixMilli()), Target: *target, Now: util.ISO(now)}, 200
}

func (a *EventAction) stageSlot(ctx context.Context, db *mongo.Database, slot string, now time.Time) (bson.A, error) {
	cursor, err := db.Collection("events").Find(ctx, bson.M{"sourceId": slot})
	if err != nil {
		return nil, err
	}
	defer cursor.Close(ctx)
	for cursor.Next(ctx) {
		var row bson.M
		if err = cursor.Decode(&row); err != nil {
			return nil, err
		}
		if !GeneratedSlot(row) {
			continue
		}
		if memberText(row, "parentEventId") != a.ID || row["workspaceGroupId"] != a.Event["workspaceGroupId"] {
			return nil, nil
		}
		if stages, _ := row["subEvents"].(bson.A); len(stages) > 0 {
			return stages, nil
		}
		selected, err := mapper.EventDetail(row, false, StoredStatus(row), false)
		if err != nil {
			return nil, err
		}
		query, _ := mapper.NewSlotQuery(dto.EventSubEventsQuery{}, now)
		if slots := query.Page(a.ID, selected).Slots; len(slots) > 0 {
			return mapper.StageRecords(slots[0].SubEventItems)
		}
		break
	}
	if err = cursor.Err(); err != nil {
		return nil, err
	}
	parent, err := mapper.EventDetail(a.Event, true, StoredStatus(a.Event), false)
	if err != nil {
		return nil, err
	}
	var day string
	if tail, ok := strings.CutPrefix(slot, a.ID+":slot:"); ok {
		_, raw, _ := strings.Cut(tail, ":")
		if date := util.ParseExactInstant(raw); date != nil {
			day = date.UTC().Format(time.DateOnly)
		}
	}
	for _, order := range []string{"upcoming", "past"} {
		query, _ := mapper.NewSlotQuery(dto.EventSubEventsQuery{View: "day", Order: order, RangeStart: day, RangeEnd: day}, now)
		for _, candidate := range query.Page(a.ID, parent).Slots {
			if candidate.ID == slot || candidate.SlotSourceID != nil && *candidate.SlotSourceID == slot {
				return mapper.StageRecords(candidate.SubEventItems)
			}
		}
	}
	return nil, nil
}

type stageRuntimes map[string]map[string]bson.M

func loadStageRuntimes(ctx context.Context, db *mongo.Database, ids []string) (stageRuntimes, error) {
	states := stageRuntimes{}
	if len(ids) == 0 {
		return states, nil
	}
	cursor, err := db.Collection("activitySubEventStageRuntime").Find(ctx, bson.M{"ownerId": bson.M{"$in": ids}, "status": bson.M{"$ne": "D"}})
	if err != nil {
		return nil, err
	}
	defer cursor.Close(ctx)
	for cursor.Next(ctx) {
		var row bson.M
		if err = cursor.Decode(&row); err != nil {
			return nil, err
		}
		owner, id := memberText(row, "ownerId"), memberText(row, "subEventId")
		if owner == "" || id == "" {
			continue
		}
		if states[owner] == nil {
			states[owner] = map[string]bson.M{}
		}
		states[owner][id] = row
	}
	return states, cursor.Err()
}

func applyRuntimeStatus(ctx context.Context, db *mongo.Database, owner string, items bson.A) error {
	states, err := loadStageRuntimes(ctx, db, []string{owner})
	if err == nil {
		states.apply(owner, items)
	}
	return err
}
func (states stageRuntimes) apply(owner string, items bson.A) {
	byID := states[owner]
	for _, v := range items {
		stage, _ := v.(bson.M)
		id := memberText(stage, "id")
		runtime := byID[id]
		if id == "" || runtime == nil {
			continue
		}
		for _, key := range []string{"stageStatus", "stageStatusReason", "stageStatusUpdatedAt", "stageFinalizedAt", "stageFinalizedByUserId"} {
			stage[key] = cmp.Or(memberText(runtime, key), memberText(stage, key))
		}
		if runtime["stageResultRevision"] != nil {
			stage["stageResultRevision"] = accounts.Count(runtime["stageResultRevision"])
		}
	}
}

func (c *StageChange) Result() bson.M {
	if c == nil {
		return nil
	}
	auto := c.Parent.Event["autoInviter"]
	if c.Allowed && c.Target.action == "start-tournament" {
		auto = false
	}
	return c.Target.result(c.Owner, c.Items[c.Index].(bson.M), c.Index, auto)
}

func stageGroupCount(event, stage bson.M) (int, error) {
	stages, err := mapper.RuntimeStages(event)
	if err != nil {
		return 0, err
	}
	if len(stages) == 0 {
		stages = bson.A{stage}
	}
	id := memberText(stage, "id")
	incoming := int32(accounts.Count(event["capacityMax"]))
	for _, v := range stages {
		row, _ := v.(bson.M)
		groups := algorithm.CountForIncoming(int32(accounts.Count(row["tournamentGroupCapacityMin"])), int32(accounts.Count(row["tournamentGroupCapacityMax"])), incoming, int32(accounts.Count(row["capacityMax"])))
		if id != "" && memberText(row, "id") == id {
			return int(groups), nil
		}
		if groups > 0 && document.IsTournamentStage(row) {
			incoming = groups * int32(accounts.Count(row["tournamentAdvancePerGroup"]))
		}
	}
	return 0, nil
}

func runtimeGroupCount(ctx context.Context, db *mongo.Database, runtime bson.M, stage string, automatic int) (int, error) {
	if runtime == nil {
		return automatic, nil
	}
	var raw bson.A
	if err := db.Collection("activitySubEventGroups").Distinct(ctx, "groupId", bson.M{"ownerId": memberID(runtime), "status": bson.M{"$ne": "D"}}).Decode(&raw); err != nil {
		return 0, err
	}
	return totalGroupCount(stage, automatic, accounts.ProfileStrings(raw)), nil
}
func totalGroupCount(stage string, automatic int, ids []string) int {
	total := automatic
	for _, id := range util.DistinctIDs(ids) {
		if suffix, ok := strings.CutPrefix(id, stage+":group:"); ok {
			n, err := strconv.Atoi(suffix)
			if err == nil && n > 0 && n <= automatic && strconv.Itoa(n) == suffix {
				continue
			}
		}
		total++
	}
	return total
}

func (c *StageChange) saveRuntime(ctx context.Context, db *mongo.Database, stage bson.M) int {
	id := memberText(stage, "id")
	if id == "" {
		return 200
	}
	automatic, err := stageGroupCount(c.Parent.Event, stage)
	if err != nil {
		return 503
	}
	collection := db.Collection("activitySubEventStageRuntime")
	var current bson.M
	err = collection.FindOne(ctx, bson.M{"ownerId": c.Owner, "subEventId": id}).Decode(&current)
	if err != nil && !errors.Is(err, mongo.ErrNoDocuments) {
		return 503
	}
	groups, err := runtimeGroupCount(ctx, db, current, id, automatic)
	if err != nil {
		return 503
	}
	patch := bson.M{"ownerId": c.Owner, "subEventId": id, "updatedUser": c.Parent.Actor, "updatedDate": c.Now, "stageResultRevision": stage["stageResultRevision"], "groupsCount": groups}
	for _, key := range []string{"stageStatus", "stageStatusReason", "stageStatusUpdatedAt", "stageFinalizedAt", "stageFinalizedByUserId"} {
		patch[key] = memberText(stage, key)
	}
	stageMetadata(patch, current, c.Owner, id, c.Parent.Actor, c.Now)
	_, code := saveStageRecord(ctx, collection, current, patch)
	return code
}

func saveStageRecord(ctx context.Context, collection *mongo.Collection, current, patch bson.M) (string, int) {
	if current == nil {
		patch["_id"] = bson.NewObjectID()
		if _, err := collection.InsertOne(ctx, patch); err != nil {
			if mongo.IsDuplicateKeyError(err) {
				return "", 409
			}
			return "", 503
		}
		return memberID(patch), 200
	}
	result, err := collection.UpdateOne(ctx, bson.M{"_id": current["_id"], "updatedDate": current["updatedDate"]}, bson.M{"$set": patch})
	if err != nil {
		return "", 503
	}
	if result.MatchedCount == 0 {
		return "", 409
	}
	return memberID(current), 200
}

func (c *StageChange) Save(ctx context.Context, db *mongo.Database, w EventLifecycleWork) int {
	if !c.Allowed {
		return 200
	}
	stage := c.Items[c.Index].(bson.M)
	id := memberText(stage, "id")
	a := c.Parent
	c.Target.apply(stage, a.Actor, c.Now)
	if c.Generated {
		if code := c.saveRuntime(ctx, db, stage); code != 200 {
			return code
		}
		if c.Target.action != "start-tournament" {
			if err := w.Enqueue(ctx, db, a.ID, a.Actor); err != nil {
				return 503
			}
			return 200
		}
	}
	code := a.persistLifecycle(ctx, db, w, lifecyclePlan{silent: true}, func(row bson.M, _ string) bson.M {
		fields := bson.M{}
		if !c.Generated {
			items, _ := row["subEvents"].(bson.A)
			index := resolveStageIndex(items, id, &c.Index)
			if index < 0 {
				return nil
			}
			local, _ := items[index].(bson.M)
			if local == nil {
				return nil
			}
			c.Target.apply(local, a.Actor, c.Now)
			fields["subEvents"], fields["currentStage"] = items, document.TournamentCurrentStage(items)
		}
		if c.Target.action == "start-tournament" {
			fields["autoInviter"] = false
			if c.Index == 0 && c.Owner == a.ID {
				fields["visibility"] = "Invitation only"
			}
		}
		return fields
	})
	if code != 200 {
		return code
	}
	var saved bson.M
	if err := db.Collection("events").FindOne(ctx, bson.M{"_id": a.Event["_id"]}).Decode(&saved); err != nil {
		return 503
	}
	a.Event = saved
	if w.Reminders(ctx, db, saved, a.Actor) != nil {
		return 503
	}
	if !c.Generated {
		if items, _ := saved["subEvents"].(bson.A); len(items) > 0 {
			if index := resolveStageIndex(items, id, &c.Index); index >= 0 {
				c.Items, c.Index = items, index
			}
		}
		return c.saveRuntime(ctx, db, c.Items[c.Index].(bson.M))
	}
	return 200
}

type StageDelivery struct {
	EventID, Actor, StageID, Action, Status, Chat string
	Messages                                      []notify.NotificationIntent
}

func (d StageDelivery) Notify(ctx context.Context, outbox notify.NotificationDelivery) error {
	for _, message := range d.Messages {
		if _, err := outbox.Enqueue(ctx, message); err != nil {
			return err
		}
	}
	return nil
}

func finalWinners(state dto.EventLeaderboardState) ([]string, string) {
	var ids []string
	names := map[string]string{}
	remember := func(id, name string) {
		if _, found := names[id]; !found {
			names[id] = name
		}
	}
	for _, g := range state.Groups {
		for _, m := range g.Members {
			remember(m.MemberID, m.MemberName)
		}
		for _, m := range g.ScoreRows {
			remember(m.MemberID, m.MemberName)
		}
		for _, m := range g.FifaRows {
			remember(m.MemberID, m.MemberName)
		}
		if len(g.AdvancingMemberIDs) > 0 {
			ids = append(ids, g.AdvancingMemberIDs...)
			continue
		}
		n := max(1, int(g.AdvancePerGroup))
		add := func(id, status string) {
			if status == "A" && n > 0 {
				ids = append(ids, id)
				n--
			}
		}
		if len(g.FifaRows) > 0 {
			for _, row := range g.FifaRows {
				add(row.MemberID, row.ParticipantState)
			}
		} else {
			for _, row := range g.ScoreRows {
				add(row.MemberID, row.ParticipantState)
			}
		}
	}
	ids = util.DistinctIDs(ids)
	var labels []string
	for _, id := range ids {
		labels = append(labels, cmp.Or(names[id], id))
	}
	labels = util.DistinctIDs(labels)
	const prefix = "The tournament has been finalized. "
	if len(labels) == 0 {
		return ids, prefix + "Results are ready."
	}
	if len(labels) == 1 {
		return ids, prefix + "Winner: " + labels[0] + "."
	}
	summary := strings.Join(labels[:min(3, len(labels))], ", ")
	if len(labels) > 3 {
		summary += " and " + strconv.Itoa(len(labels)-3) + " more"
	}
	return ids, prefix + "Winners: " + summary + "."
}

func stageRecipients(ctx context.Context, db *mongo.Database, id string, fallback []string) ([]string, error) {
	if id == "" {
		return fallback, nil
	}
	rows, err := store.Find[bson.M](ctx, db.Collection("activityMembers"), bson.M{"ownerType": "group", "status": "accepted", "ownerId": bson.M{"$regex": "^" + regexp.QuoteMeta(id) + ":group:"}}, options.Find().SetProjection(bson.M{"userId": 1}))
	if err != nil {
		return nil, err
	}
	var recipients []string
	for _, m := range rows {
		recipients = append(recipients, memberText(m, "userId"))
	}
	if recipients = util.DistinctIDs(recipients); len(recipients) == 0 {
		return fallback, nil
	}
	return recipients, nil
}

func stagePayload(event, stage bson.M) (map[string]string, error) {
	items, err := mapper.RuntimeStages(event)
	if err != nil {
		return nil, err
	}
	index, total := 0, 0
	for _, v := range items {
		row, _ := v.(bson.M)
		if !document.IsTournamentStage(row) || accounts.Count(row["capacityMax"]) == 0 && !document.HasLeaderboard(row) {
			continue
		}
		total++
		if index == 0 && memberText(row, "id") != "" && memberText(row, "id") == memberText(stage, "id") {
			index = total
		}
	}
	payload := map[string]string{"stageIndex": strconv.Itoa(max(1, index)), "stageTotal": strconv.Itoa(max(1, total))}
	if rev := accounts.Count(stage["stageResultRevision"]); rev > 1 {
		payload["stageResultRevision"] = strconv.Itoa(rev)
	}
	return payload, nil
}

func stageLabels(base map[string]string, key, tone string) map[string]string {
	p := maps.Clone(base)
	p["notification_title_key"] = "notification.event." + key + ".title"
	p["notification_message_key"] = "notification.event." + key + ".message"
	if tone != "" {
		p["notification_tone"] = tone
	}
	return p
}

func (c *StageChange) Delivery(ctx context.Context, db *mongo.Database, user bson.M) (StageDelivery, error) {
	var d StageDelivery
	if !c.Allowed {
		return d, nil
	}
	a := c.Parent
	stage := c.Items[c.Index].(bson.M)
	id := memberText(stage, "id")
	title := cmp.Or(memberText(stage, "name"), id, "Stage")
	d = StageDelivery{EventID: a.ID, Actor: a.Actor, Action: c.Target.action, Status: c.Target.status, StageID: cmp.Or(id, strconv.Itoa(c.Index))}
	admins, _ := a.Before["admins"].([]string)
	admins = util.DistinctIDs(append(slices.Clone(admins), memberText(a.Event, "creatorUserId")))
	members, _ := a.Before["acceptedMemberUserIds"].([]string)
	audience := util.DistinctIDs(append(slices.Clone(admins), members...))
	send := func(actor, kind, scope string, recipients []string, subject, body string, payload map[string]string) {
		if len(recipients) == 0 {
			return
		}
		d.Messages = append(d.Messages, stageNotice(a.Event, title, d.Action, actor, kind, scope, recipients, subject, body, payload))
	}
	if d.Action == "resume-tournament" {
		d.Chat = "Tournament review resumed at " + title + "."
	}
	switch {
	case d.Action == "start-tournament" || d.Action == "reopen-scores" || d.Status == "F":
		payload, err := stagePayload(a.Event, stage)
		if err != nil {
			return d, err
		}
		participants, err := stageRecipients(ctx, db, id, audience)
		if err != nil {
			return d, err
		}
		others := slices.DeleteFunc(slices.Clone(participants), func(uid string) bool { return uid == a.Actor })
		switch d.Action {
		case "start-tournament":
			payload["notification_avatar_tone"], payload["notification_avatar_icon"] = "stage", "emoji_events"
			send(a.Actor, "event-tournament-started", "event-participants", others, title+" started", title+" has started. Groups are ready.", stageLabels(payload, "stage.started", ""))
			d.Chat = "The tournament has started at " + title + "."
		case "reopen-scores":
			send(a.Actor, "event-stage-scores-under-review", "event-stage-participants", others, title+" scores under review", title+" scores were reopened and are under review.", stageLabels(payload, "stage.scores-under-review", "info"))
			d.Chat = "Scores for " + title + " were reopened."
		default:
			send(a.Actor, "event-stage-finalized", "event-stage-participants", others, title+" finalized", title+" has been finalized.", stageLabels(payload, "stage.finalized", "info"))
			d.Chat = title + " was finalized."
			if c.Index == len(c.Items)-1 {
				state, err := Leaderboard(ctx, db, user, a.ID, id)
				if err != nil {
					state = dto.EventLeaderboardState{}
				}
				winners, chat := finalWinners(state)
				d.Chat = chat
				recipients := map[string]bool{}
				for _, uid := range participants {
					recipients[uid] = true
				}
				winners = slices.DeleteFunc(winners, func(uid string) bool { return !recipients[uid] })
				if len(winners) > 0 {
					for _, uid := range winners {
						delete(recipients, uid)
					}
					rest := slices.DeleteFunc(slices.Clone(participants), func(uid string) bool { return !recipients[uid] })
					payload["eventScope"], payload["senderName"], payload["tournamentComplete"] = "tournament-outcome", "MyScoutee System", "true"
					payload["notification_avatar_tone"], payload["notification_avatar_icon"] = "stage", "emoji_events"
					send("scheduler", "event-tournament-won", "event-tournament-winners", winners, "Won the tournament", "You won in "+title+".", stageLabels(payload, "tournament.won", "success"))
					send("scheduler", "event-tournament-not-won", "event-tournament-non-winners", rest, "Did not win the tournament", "You did not win in "+title+".", stageLabels(payload, "tournament.not-won", "warning"))
				}
			}
		}
	case d.Status == "SR":
		send(a.Actor, "event-stage-review", "event-admins", admins, "Tournament scores need review", title+" is closed. Please fill scores and finalize the stage.", nil)
		send(a.Actor, "event-stage-closed", "event-participants", audience, "Tournament stage closed", title+" is closed while scores are reviewed.", nil)
		if d.Chat == "" {
			d.Chat = title + " was closed for score review."
		}
	case d.Status == "S":
		send(a.Actor, "event-tournament-suspended", "event-participants", audience, "Tournament suspended", title+" is paused while the organizers review it.", nil)
		d.Chat = "The tournament was suspended at " + title + "."
	}
	return d, nil
}
