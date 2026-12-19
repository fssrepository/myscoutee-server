package service

import (
	"cmp"
	"context"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	shared "github.com/fssrepository/myscoutee-server/go/common/dto"
	access "github.com/fssrepository/myscoutee-server/go/domain/access/security"
	"github.com/fssrepository/myscoutee-server/go/domain/events/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/events/mapper"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"slices"
	"strconv"
	"strings"
	"time"
)

func detailScore(row bson.M) int {
	score := 0
	if uid := memberText(row, "creatorUserId"); uid != "" && uid == memberText(row, "ownerUserId") {
		score += 1000000
	}
	for k, weight := range map[string]int{"subEventDefinitions": 10000, "slotTemplates": 1000, "policies": 100} {
		list, _ := row[k].(bson.A)
		score += len(list) * weight
	}
	if row["pricing"] != nil {
		score += 50
	}
	if memberText(row, "sourceLink") != "" {
		score += 10
	}
	if memberText(row, "blindMode") != "" {
		score += 5
	}
	return score
}

func VisibleDetail(ctx context.Context, db *mongo.Database, user bson.M, id string) (bson.M, error) {
	row, _, err := visibleRecord(ctx, db, user, id, false)
	return row, err
}

func LoadEventDetail(ctx context.Context, db *mongo.Database, user bson.M, id string) (*dto.EventDetail, error) {
	row, admin, err := visibleRecord(ctx, db, user, id, true)
	if row == nil || err != nil {
		return nil, err
	}
	return mapDetail(row, admin)
}
func ModerationDetail(ctx context.Context, db *mongo.Database, id, owner string) (*dto.EventDetail, error) {
	row, err := store.One[bson.M](db.Collection("events").FindOne(ctx, bson.M{"sourceId": id, "ownerUserId": owner}))
	if row == nil || err != nil {
		return nil, err
	}
	return mapDetail(*row, true)
}
func mapDetail(row bson.M, admin bool) (*dto.EventDetail, error) {
	total := accounts.Count(row["capacityTotal"])
	full := total > 0 && accounts.Count(row["acceptedMembers"]) >= total
	if row["slotsEnabled"] == true && row["generated"] != true {
		slots, _ := row["upcomingSlots"].(bson.A)
		full = slotParentFull(slots)
	}
	return mapper.EventDetail(row, admin, StoredStatus(row), row["full"] == true || full)
}

func visibleRecord(ctx context.Context, db *mongo.Database, user bson.M, id string, full bool) (bson.M, bool, error) {
	uid := memberText(user, "userId")
	if uid == "" || strings.TrimSpace(id) == "" {
		return nil, false, nil
	}
	best, err := selectDetailRecord(ctx, db, id, full)
	if err != nil {
		return nil, false, err
	}
	if best == nil || best["workspaceGroupId"] != user["workspaceGroupId"] {
		return nil, false, nil
	}
	creator := memberText(best, "creatorUserId")
	if creator == uid {
		return best, true, nil
	}
	snapshot, err := memberSnapshot(ctx, db, "event", memberText(best, "sourceId"), true)
	if err != nil {
		return nil, false, err
	}
	for _, k := range []string{"admins", "acceptedMemberUserIds", "pendingRequestMemberUserIds", "invitedMemberUserIds"} {
		ids, _ := snapshot[k].([]string)
		if slices.Contains(ids, uid) {
			return best, k == "admins", nil
		}
	}
	kind := strings.ToLower(memberText(best, "eventType"))
	if best["generated"] == true || memberText(best, "parentEventId") != "" || kind == "slot" || kind == "tournament-room" || StoredStatus(best) != "A" {
		return nil, false, nil
	}
	switch memberText(best, "visibility") {
	case "Invitation only":
		return nil, false, nil
	case "Friends only":
		ok, err := (accounts.FriendshipFacts{DB: db}).PairExists(ctx, creator, uid)
		if err != nil || !ok {
			return nil, false, err
		}
	}
	return best, false, nil
}

func preferredRecord(ctx context.Context, db *mongo.Database, id string) (bson.M, error) {
	return selectDetailRecord(ctx, db, id, false)
}
func selectDetailRecord(ctx context.Context, db *mongo.Database, id string, full bool) (bson.M, error) {
	opts := options.Find()
	if !full {
		opts.SetProjection(bson.M{"ownerUserId": 1, "creatorUserId": 1, "subEventDefinitions": 1, "slotTemplates": 1, "policies": 1, "pricing": 1, "sourceLink": 1, "blindMode": 1, "workspaceGroupId": 1, "sourceId": 1, "eventType": 1, "generated": 1, "parentEventId": 1, "visibility": 1, "status": 1})
	}
	rows, err := store.Find[bson.M](ctx, db.Collection("events"), bson.M{"sourceId": strings.TrimSpace(id)}, opts)
	if err != nil {
		return nil, err
	}
	var best bson.M
	highest := -1
	for _, row := range rows {
		if score := detailScore(row); score > highest {
			best, highest = row, score
		}
	}
	return best, nil
}

func LoadSubEvents(ctx context.Context, db *mongo.Database, user bson.M, q dto.EventSubEventsQuery) (*dto.EventSubEventsResult, int) {
	row, id, err := definitionParent(ctx, db, user, q.EventID, false)
	if err != nil {
		return nil, 503
	}
	if row == nil {
		return nil, 200
	}
	query, valid := mapper.NewSlotQuery(q, time.Now())
	if !valid {
		return nil, 400
	}
	parent, err := mapper.EventDetail(row, false, StoredStatus(row), false)
	if err != nil {
		return nil, 503
	}
	page := query.Page(id, parent)
	if len(page.Slots) == 0 {
		slot, err := mainRuntimeSlot(ctx, db, parent, row)
		if err != nil {
			return nil, 503
		}
		if slot != nil && (strings.TrimSpace(q.CalendarTimeZone) == "" || query.Overlaps(*slot)) {
			page.Slots = []dto.EventSubEventsSlot{*slot}
			page.Total = 1
			page.NextCursor = nil
		}
	}
	uid := memberText(user, "userId")
	var states map[[2]string]bson.M
	if q.ParticipantOnly && len(page.Slots) > 0 {
		if hasMainEvent(page.Slots) {
			snapshot, err := JoinSnapshot(ctx, db, id)
			if err != nil {
				return nil, 503
			}
			if !joinHas(snapshot, "acceptedMemberUserIds", uid) {
				page.Slots = []dto.EventSubEventsSlot{}
			}
		} else {
			states, err = stageStates(ctx, db, page.Slots)
			if err != nil {
				return nil, 503
			}
			page.Slots, err = participantSlots(ctx, db, page.Slots, uid, states)
			if err != nil {
				return nil, 503
			}
		}
	}
	if query.Calendar {
		page.Total = len(page.Slots)
		page.Slots, page.CalendarCells = query.Compact(page.Slots)
	}
	if len(page.Slots) > 0 {
		if states == nil {
			states, err = stageStates(ctx, db, page.Slots)
			if err != nil {
				return nil, 503
			}
		}
		resources, err := slotResources(ctx, db, page.Slots, uid)
		if err != nil {
			return nil, 503
		}
		mapper.ApplySlotStates(page.Slots, resources, states)
	}
	page.CanAccessResources, err = access.EventMemberAllowed(ctx, db, "resource.assign.subject", id, user)
	if err != nil {
		return nil, 503
	}
	return &page, 200
}

func mainRuntimeSlot(ctx context.Context, db *mongo.Database, parent *dto.EventDetail, row bson.M) (*dto.EventSubEventsSlot, error) {
	if parent.ID == "" || !mainRuntimeOwner(row) {
		return nil, nil
	}
	var runtime bson.M
	err := db.Collection("activityEventRuntimeItems").FindOne(ctx, bson.M{"eventId": parent.ID, "runtimeKind": "MAIN_EVENT", "status": bson.M{"$ne": "D"}}).Decode(&runtime)
	if err == mongo.ErrNoDocuments {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	members, err := JoinSnapshot(ctx, db, parent.ID)
	if err != nil {
		return nil, err
	}
	id := cmp.Or(memberText(runtime, "recordId"), memberID(runtime))
	field := func(key, fallback string) string { return cmp.Or(memberText(runtime, key), fallback) }
	from, to := field("startAtIso", parent.StartAtISO), field("endAtIso", parent.EndAtISO)
	item := mapper.MainEventItem(parent, parent.ID, id, from, to)
	item.ID = &id
	item.Name = new(field("title", parent.Title))
	item.Description = new(field("description", parent.Subtitle))
	item.Location = new(field("location", parent.Location))
	item.CreatedByUserID = new(field("createdByUserId", parent.CreatorUserID))
	if members != nil {
		item.MembersAccepted = new(int32(accounts.Count(members["acceptedMembers"])))
		item.MembersPending = new(int32(accounts.Count(members["pendingMembers"])))
	}
	return &dto.EventSubEventsSlot{ID: id, ParentEventID: parent.ID, Title: item.Name, Timeframe: new(field("timeframe", parent.Timeframe)), StartAt: from, EndAt: to, SubEventItems: []shared.SubEventItem{item}}, nil
}

func hasMainEvent(slots []dto.EventSubEventsSlot) bool {
	for _, slot := range slots {
		for _, item := range slot.SubEventItems {
			if item.RuntimeKind != nil && *item.RuntimeKind == "MAIN_EVENT" {
				return true
			}
		}
	}
	return false
}

func stageStates(ctx context.Context, db *mongo.Database, slots []dto.EventSubEventsSlot) (map[[2]string]bson.M, error) {
	return readSlotStates(ctx, db, slots, "activitySubEventStageRuntime", "")
}
func slotResources(ctx context.Context, db *mongo.Database, slots []dto.EventSubEventsSlot, uid string) (map[[2]string]bson.M, error) {
	if !hasMainEvent(slots) {
		return nil, nil
	}
	return readSlotStates(ctx, db, slots, "activityResources", uid)
}

func readSlotStates(ctx context.Context, db *mongo.Database, slots []dto.EventSubEventsSlot, collection, uid string) (map[[2]string]bson.M, error) {
	states := map[[2]string]bson.M{}
	var owners []string
	for _, slot := range slots {
		owner := mapper.SlotOwner(&slot)
		owners = append(owners, owner)
		for _, item := range slot.SubEventItems {
			if item.ID != nil {
				states[[2]string{owner, *item.ID}] = nil
			}
		}
	}
	if len(states) == 0 {
		return states, nil
	}
	filter := bson.M{"ownerId": bson.M{"$in": util.DistinctIDs(owners)}, "status": bson.M{"$ne": "D"}}
	projection := bson.M{"ownerId": 1, "subEventId": 1}
	fields := "stageStatus stageStatusReason stageStatusUpdatedAt stageFinalizedAt stageFinalizedByUserId groupsCount stageResultRevision"
	if uid != "" {
		filter["assetOwnerUserId"] = uid
		fields = "assetAssignmentIds assetSettingsByType supplyContributionEntriesByAssetId resourceMetricsByType"
	}
	for _, key := range strings.Fields(fields) {
		projection[key] = 1
	}
	rows, err := store.Find[bson.M](ctx, db.Collection(collection), filter, options.Find().SetProjection(projection))
	if err != nil {
		return nil, err
	}
	for _, row := range rows {
		key := [2]string{memberText(row, "ownerId"), memberText(row, "subEventId")}
		if _, ok := states[key]; ok {
			states[key] = row
		}
	}
	return states, nil
}

type slotParticipation struct {
	events, groups []string
	items          [][]string
}

func participantSlots(ctx context.Context, db *mongo.Database, slots []dto.EventSubEventsSlot, uid string, states map[[2]string]bson.M) ([]dto.EventSubEventsSlot, error) {
	var runtimes []string
	for _, v := range states {
		if v != nil {
			runtimes = append(runtimes, memberID(v))
		}
	}
	manual := map[string][]string{}
	if len(runtimes) > 0 {
		rows, err := store.Find[bson.M](ctx, db.Collection("activitySubEventGroups"), bson.M{"ownerId": bson.M{"$in": runtimes}, "status": bson.M{"$ne": "D"}}, options.Find().SetProjection(bson.M{"groupId": 1, "ownerId": 1}))
		if err != nil {
			return nil, err
		}
		for _, row := range rows {
			key := memberText(row, "ownerId")
			manual[key] = append(manual[key], memberText(row, "groupId"))
		}
	}
	candidates := make([]slotParticipation, len(slots))
	owners := map[string][]string{}
	for i, slot := range slots {
		owner := mapper.SlotOwner(&slot)
		c := &candidates[i]
		c.events = util.DistinctIDs([]string{owner, slot.ID})
		for j, item := range slot.SubEventItems {
			sub := "subevent-" + strconv.Itoa(j+1)
			if item.ID != nil {
				sub = cmp.Or(strings.TrimSpace(*item.ID), sub)
			}
			ids := []string{sub}
			for _, event := range c.events {
				ids = append(ids, event+":"+sub)
			}
			c.items = append(c.items, ids)
			owners["subEvent"] = append(owners["subEvent"], ids...)
			if state := states[[2]string{owner, sub}]; state != nil {
				c.groups = append(c.groups, manual[memberID(state)]...)
			}
			if item.GroupsCount != nil {
				for n := range max(0, int(*item.GroupsCount)) {
					number := strconv.Itoa(n + 1)
					c.groups = append(c.groups, sub+":group:"+number, sub+"-group-"+number)
				}
			}
		}
		owners["event"] = append(owners["event"], c.events...)
		owners["group"] = append(owners["group"], c.groups...)
	}
	accepted := map[string]map[string]bool{}
	for kind := range owners {
		ids := util.DistinctIDs(owners[kind])
		if len(ids) == 0 {
			continue
		}
		rows, err := store.Find[bson.M](ctx, db.Collection("activityMembers"), bson.M{"userId": uid, "status": "accepted", "ownerType": kind, "ownerId": bson.M{"$in": ids}}, options.Find().SetProjection(bson.M{"ownerId": 1}))
		if err != nil {
			return nil, err
		}
		accepted[kind] = map[string]bool{}
		for _, row := range rows {
			accepted[kind][memberText(row, "ownerId")] = true
		}
	}
	has := func(kind string, ids []string) bool {
		return slices.ContainsFunc(ids, func(id string) bool { return accepted[kind][id] })
	}
	out := slots[:0]
	for i, slot := range slots {
		c := candidates[i]
		all := has("event", c.events) || has("group", c.groups)
		var items []shared.SubEventItem
		if !all {
			for j, item := range slot.SubEventItems {
				if !has("subEvent", c.items[j]) {
					continue
				}
				if item.GroupsCount != nil && *item.GroupsCount > 0 || item.TournamentLeaderboardType != nil && (strings.EqualFold(strings.TrimSpace(*item.TournamentLeaderboardType), "Score") || strings.EqualFold(strings.TrimSpace(*item.TournamentLeaderboardType), "Fifa")) {
					all = true
					break
				}
				items = append(items, item)
			}
		}
		if !all {
			if len(items) == 0 {
				continue
			}
			slot.SubEventItems = items
		}
		out = append(out, slot)
	}
	return out, nil
}

func mainRuntimeOwner(row bson.M) bool {
	if row["generated"] == true || slices.Contains([]string{"D", "T", "I"}, StoredStatus(row)) {
		return false
	}
	if row["slotsEnabled"] == true {
		slots, _ := row["slotTemplates"].(bson.A)
		for _, v := range slots {
			if item, ok := v.(bson.M); ok && item["closed"] != true {
				return false
			}
		}
	}
	if row["subEventsEnabled"] == true {
		for _, key := range []string{"subEventDefinitions", "subEvents"} {
			items, _ := row[key].(bson.A)
			if slices.ContainsFunc(items, func(v any) bool { return v != nil }) {
				return false
			}
		}
	}
	return true
}

func syncMainRuntime(ctx context.Context, db *mongo.Database, event bson.M, now, actor string, scheduled bool) error {
	id := memberText(event, "sourceId")
	coll := db.Collection("activityEventRuntimeItems")
	key := bson.M{"eventId": id, "runtimeKind": "MAIN_EVENT"}
	prev, err := store.One[bson.M](coll.FindOne(ctx, key))
	if err != nil {
		return err
	}
	var old bson.M
	if prev != nil {
		old = *prev
	}
	if !scheduled && !mainRuntimeOwner(event) {
		if old == nil || old["status"] == "D" {
			return nil
		}
		_, err = coll.UpdateOne(ctx, bson.M{"_id": old["_id"]}, bson.M{"$set": bson.M{"status": "D", "updatedUser": actor, "updatedDate": now}})
		return err
	}
	patch := bson.M{"ownerId": id, "subEventId": nil, "status": "A", "createdByUserId": memberText(event, "creatorUserId"), "description": memberText(event, "subtitle")}
	for _, k := range []string{"title", "timeframe", "startAtIso", "endAtIso", "location"} {
		patch[k] = memberText(event, k)
	}
	matches := memberText(old, "recordId") != "" && memberText(old, "syncKey") != ""
	for k := range patch {
		matches = matches && memberText(old, k) == memberText(patch, k)
	}
	if !scheduled && matches {
		return nil
	}
	patch["updatedUser"], patch["updatedDate"] = actor, now
	if memberText(old, "recordId") == "" {
		patch["recordId"] = "main-event:" + id
	}
	if memberText(old, "syncKey") == "" {
		if scheduled {
			patch["syncKey"] = "scheduler:main-event-runtime:" + id
		} else {
			patch["syncKey"] = util.UUID()
		}
	}
	if memberText(old, "createdDate") == "" {
		patch["createdDate"], patch["createdUser"] = now, actor
	}
	_, err = coll.UpdateOne(ctx, key, bson.M{"$set": patch}, options.UpdateOne().SetUpsert(true))
	return err
}
