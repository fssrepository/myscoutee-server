package service

import (
	"cmp"
	"context"
	"encoding/json"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	topics "github.com/fssrepository/myscoutee-server/go/common/util"
	profiles "github.com/fssrepository/myscoutee-server/go/domain/accounts/api"
	"github.com/fssrepository/myscoutee-server/go/domain/events/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/events/mapper"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"maps"
	"math"
	"slices"
	"strings"
	"time"
)

type EventListReads struct {
	Weights      func(context.Context, *mongo.Database, string) (map[string]float64, error)
	CardStates   func(context.Context, *mongo.Database, string, []string) (map[string]string, map[string]string, error)
	PendingJoins func(context.Context, *mongo.Database, string, []string) (map[string]bool, error)
}

type eventList struct {
	mapper.MappingContext
	reads   EventListReads
	uid     string
	rows    []bson.M
	tracked map[string]bool
}

func eventCardFields() bson.M {
	fields := bson.M{}
	for _, name := range []string{"workspaceGroupId", "sourceId", "campaignId", "ownerUserId", "status", "admins", "avatar", "title", "subtitle", "timeframe", "unread", "activity", "creatorUserId", "creatorName", "creatorInitials", "creatorCity", "organizerUserId", "visibility", "startAtIso", "endAtIso", "distanceKm", "imageUrl", "location", "locationCoordinates", "capacityMin", "capacityMax", "capacityTotal", "full", "ticketing", "approvalRequired", "paymentDeadlineHours", "paymentDeadlineEnabled", "pricing", "policiesEnabled", "policies", "parentEventId", "slotTemplateId", "generated", "eventType", "mode", "slotsEnabled", "slotTemplates", "upcomingSlots", "subEventsEnabled", "subEventDefinitions", "subEvents", "currentStage", "acceptedMembers", "pendingMembers", "acceptedMemberUserIds", "pendingMemberUserIds", "invitedMemberUserIds", "pendingRequestMemberUserIds", "topics", "rating", "boost", "affinity"} {
		fields[name] = 1
	}
	return fields
}

func listSource(row bson.M) string { return memberText(row, "sourceId") }
func listIDs(rows []bson.M) []string {
	ids := make([]string, 0, len(rows))
	for _, r := range rows {
		ids = append(ids, listSource(r))
	}
	return util.DistinctIDs(ids)
}
func eventOrder(a, b bson.M) int {
	if n := cmp.Compare(util.SortableDate(memberText(a, "startAtIso")), util.SortableDate(memberText(b, "startAtIso"))); n != 0 {
		return n
	}
	return strings.Compare(listSource(a), listSource(b))
}

func (l *eventList) find(ctx context.Context, db *mongo.Database, q bson.M, cards bool) ([]bson.M, error) {
	q["workspaceGroupId"] = l.Viewer["workspaceGroupId"]
	opts := options.Find()
	if cards {
		fields := eventCardFields()
		if q["status"] == "A" {
			for _, key := range []string{"creatorGender", "blindMode", "sourceLink", "autoInviter", "frequency"} {
				fields[key] = 1
			}
		}
		opts.SetProjection(fields).SetSort(bson.D{{Key: "startAtIso", Value: 1}, {Key: "sourceId", Value: 1}})
	}
	rows, err := store.Find[bson.M](ctx, db.Collection("events"), q, opts)
	if err != nil {
		return nil, err
	}
	rows = slices.DeleteFunc(rows, func(row bson.M) bool { return listSource(row) == "" })
	for _, row := range rows {
		row["status"] = StoredStatus(row)
	}
	return rows, nil
}

func (l *eventList) byIDs(ctx context.Context, db *mongo.Database, ids []string, cards bool) ([]bson.M, error) {
	if len(ids) == 0 {
		return nil, nil
	}
	return l.find(ctx, db, bson.M{"sourceId": bson.M{"$in": ids}}, cards)
}

func preferredListRows(rows []bson.M) []bson.M {
	result := make([]bson.M, 0, len(rows))
	pos := map[string]int{}
	for _, row := range rows {
		id := listSource(row)
		if i, ok := pos[id]; ok {
			prev := result[i]
			if eventRecordRank(row) > eventRecordRank(prev) || eventRecordRank(row) == eventRecordRank(prev) && accounts.Count(row["acceptedMembers"]) >= accounts.Count(prev["acceptedMembers"]) {
				result[i] = row
			}
		} else {
			pos[id] = len(result)
			result = append(result, row)
		}
	}
	return result
}

// The unpaged API uses current rosters. Paged cards use the stored counters.
func (l *eventList) snapshots(ctx context.Context, db *mongo.Database) error {
	events := preferredListRows(l.rows)
	rosters, err := ownerRosterFields(ctx, db, "event", listIDs(events), bson.M{"ownerId": 1, "ownerType": 1, "userId": 1, "role": 1, "status": 1, "actionAtIso": 1, "requestKind": 1, "pendingSource": 1, "organizerOnly": 1})
	if err != nil {
		return err
	}
	var legacy []string
	for id, rows := range rosters {
		if slices.ContainsFunc(rows, func(row bson.M) bool {
			return !slices.Contains([]string{"Admin", "Manager", "Member"}, memberText(row, "role"))
		}) {
			legacy = append(legacy, id)
		}
	}
	managers, err := managersByEvent(ctx, db, legacy)
	if err != nil {
		return err
	}
	l.Snapshots = map[string]bson.M{}
	l.PendingKinds = map[string]string{}
	for _, event := range events {
		id := listSource(event)
		rows := rosters[id]
		snapshot := rosterSnapshot("event", id, event, rows, managers[id], true)
		snapshot["capacityTotal"] = event["capacityTotal"]
		l.Snapshots[id] = snapshot
		for _, row := range rows {
			if memberText(row, "userId") == l.uid && memberStatus(row) == "pending" {
				l.PendingKinds[id] = memberText(row, "requestKind")
				break
			}
		}
	}
	return nil
}

func rootEvent(row bson.M) bool {
	return !GeneratedSlot(row) && !strings.EqualFold(memberText(row, "eventType"), "tournament-room")
}
func (l *eventList) memberIDs(row bson.M, key string) []string {
	if s := l.Snapshots[listSource(row)]; s != nil {
		ids, _ := s[key].([]string)
		return ids
	}
	return accounts.ProfileStrings(row[key])
}
func (l *eventList) admin(row bson.M) bool {
	return memberText(row, "creatorUserId") == l.uid || slices.Contains(l.memberIDs(row, "admins"), l.uid)
}
func (l *eventList) forOwner(row bson.M, owner string) bson.M {
	out := maps.Clone(row)
	out["ownerUserId"] = owner
	admins := util.DistinctIDs(append(slices.Clone(l.memberIDs(row, "admins")), memberText(row, "creatorUserId")))
	list := make(bson.A, 0, len(admins))
	for _, id := range admins {
		list = append(list, id)
	}
	out["admins"] = list
	return out
}

func (l *eventList) load(ctx context.Context, db *mongo.Database, kind string, paged bool) error {
	direct := kind == "my-events" || kind == "drafts" || kind == "invitations"
	cards := paged || kind == "trash"
	if kind != "attending" {
		q := bson.M{"sourceId": bson.M{"$exists": true, "$ne": ""}, "generated": bson.M{"$ne": true}}
		if cards {
			q["$or"] = bson.A{bson.M{"ownerUserId": l.uid}, bson.M{"admins": l.uid}}
		} else {
			q["admins"] = l.uid
		}
		rows, err := l.find(ctx, db, q, cards)
		if err != nil {
			return err
		}
		slices.SortStableFunc(rows, eventOrder)
		l.rows = rows
	}
	if !direct {
		if err := l.loadMembership(ctx, db, kind == "trash"); err != nil {
			return err
		}
		tracked := map[string]bool{}
		for id := range l.Membership {
			tracked[id] = true
		}
		if !cards {
			// The full list collapses a slot membership to the parent event.
			children, err := l.byIDs(ctx, db, slices.Collect(maps.Keys(tracked)), false)
			if err != nil {
				return err
			}
			for _, row := range children {
				if parent := memberText(row, "parentEventId"); parent != "" && GeneratedSlot(row) {
					delete(tracked, listSource(row))
					tracked[parent] = true
				}
			}
		}
		l.tracked = maps.Clone(tracked)
		for _, r := range l.rows {
			delete(tracked, listSource(r))
		}
		members, err := l.byIDs(ctx, db, slices.Collect(maps.Keys(tracked)), cards)
		if err != nil {
			return err
		}
		l.rows = append(l.rows, members...)
		if kind == "attending" {
			l.rows = preferredListRows(l.rows)
		} else if cards {
			if err := l.loadWatches(ctx, db); err != nil {
				return err
			}
			extra, err := l.byIDs(ctx, db, slices.Collect(maps.Keys(l.Watched)), true)
			if err != nil {
				return err
			}
			for _, r := range extra {
				if rootEvent(r) && r["status"] != "T" {
					l.rows = append(l.rows, r)
				}
			}
		}
	}
	if !cards && kind != "calendar" {
		return l.snapshots(ctx, db)
	}
	return nil
}

func (l *eventList) directRows() []bson.M {
	out := []bson.M{}
	for _, row := range l.rows {
		if memberText(row, "ownerUserId") == l.uid || slices.Contains(accounts.ProfileStrings(row["admins"]), l.uid) {
			out = append(out, row)
		}
	}
	slices.SortStableFunc(out, eventOrder)
	return out
}
func (l *eventList) hosting(drafts bool) []bson.M {
	seen := map[string]bool{}
	out := []bson.M{}
	for _, r := range l.directRows() {
		id := listSource(r)
		if !seen[id] && r["status"] != "T" && l.admin(r) {
			seen[id] = true
			if !drafts || r["status"] != "A" {
				out = append(out, l.forOwner(r, l.uid))
			}
		}
	}
	return out
}
func (l *eventList) invitations(ctx context.Context, db *mongo.Database) ([]bson.M, error) {
	trash := map[string]bool{}
	for _, r := range l.directRows() {
		if r["status"] == "T" {
			trash[listSource(r)] = true
		}
	}
	invited, err := l.find(ctx, db, bson.M{"invitedMemberUserIds": l.uid, "status": "A", "generated": bson.M{"$ne": true}, "sourceId": bson.M{"$exists": true, "$ne": ""}}, false)
	if err != nil {
		return nil, err
	}
	unique := map[string]bson.M{}
	for _, r := range invited {
		id := listSource(r)
		if !trash[id] && (slices.Contains(l.memberIDs(r, "invitedMemberUserIds"), l.uid) || l.Membership[id] == "I") {
			unique[id] = l.forOwner(r, l.uid)
		}
	}
	out := slices.Collect(maps.Values(unique))
	slices.SortStableFunc(out, eventOrder)
	return out, nil
}
func (l *eventList) userRows(kind string) []bson.M {
	out := []bson.M{}
	if kind == "attending" {
		for _, r := range l.rows {
			status := l.Membership[listSource(r)]
			if memberText(r, "creatorUserId") != l.uid && r["status"] != "T" && (status == "accepted" || status == "pending") {
				out = append(out, l.forOwner(r, l.uid))
			}
		}
		return out
	}
	direct := map[string]bool{}
	roots := []bson.M{}
	for _, row := range l.rows {
		if !rootEvent(row) {
			continue
		}
		roots = append(roots, row)
		id := listSource(row)
		if memberText(row, "ownerUserId") != l.uid {
			continue
		}
		if l.admin(row) {
			out = append(out, row)
		} else if row["status"] == "T" || l.tracked[id] || l.Membership[id] != "" {
			out = append(out, l.forOwner(row, l.uid))
		} else {
			continue
		}
		direct[id] = true
	}
	for _, r := range preferredListRows(roots) {
		id := listSource(r)
		if memberText(r, "creatorUserId") != l.uid && r["status"] != "T" && !direct[id] && (l.tracked[id] || l.Membership[id] != "") {
			out = append(out, l.forOwner(r, l.uid))
		}
	}
	if kind == "trash" {
		out = slices.DeleteFunc(out, func(r bson.M) bool { return r["status"] != "T" && l.Membership[listSource(r)] != "deleted" })
	}
	return out
}

func (l *eventList) details(ctx context.Context, db *mongo.Database, page []bson.M) ([]dto.Event, error) {
	if len(page) == 0 {
		return []dto.Event{}, nil
	}
	sources := listIDs(page)
	full, err := l.byIDs(ctx, db, sources, false)
	if err != nil {
		return nil, err
	}
	byDoc, bySource := map[string]bson.M{}, map[string]bson.M{}
	for _, r := range full {
		if id := memberID(r); id != "" {
			byDoc[id] = r
		}
	}
	for _, r := range preferredListRows(full) {
		bySource[listSource(r)] = r
	}
	hydrated := make([]bson.M, 0, len(page))
	creators := []string{}
	for _, r := range page {
		row := byDoc[memberID(r)]
		if row == nil {
			row = bySource[listSource(r)]
		}
		if row == nil {
			row = r
		}
		if owner := memberText(r, "ownerUserId"); owner != "" && memberText(row, "ownerUserId") != owner {
			row = l.forOwner(row, owner)
		}
		hydrated = append(hydrated, row)
		creators = append(creators, cmp.Or(memberText(row, "organizerUserId"), memberText(row, "creatorUserId")))
	}
	m := l.MappingContext
	m.Checkout, m.PendingReasons, err = l.reads.CardStates(ctx, db, l.uid, sources)
	if err != nil {
		return nil, err
	}
	if ids := util.DistinctIDs(creators); len(ids) > 0 {
		users, err := store.Find[bson.M](ctx, db.Collection("users"), bson.M{"userId": bson.M{"$in": ids}}, options.Find().SetProjection(bson.M{"userId": 1, "images": 1}))
		if err != nil {
			return nil, err
		}
		m.Avatars = map[string]string{}
		for _, u := range users {
			if images := accounts.ProfileStrings(u["images"]); len(images) > 0 {
				m.Avatars[memberText(u, "userId")] = images[0]
			}
		}
	}
	return mapEvents(m, hydrated)
}

func mapEvents(m mapper.MappingContext, rows []bson.M) ([]dto.Event, error) {
	out := make([]dto.Event, 0, len(rows))
	for _, r := range rows {
		item, err := m.Event(r)
		if err != nil {
			return nil, err
		}
		out = append(out, *item)
	}
	return out, nil
}

func eventWindow(rows []bson.M, limit int, cursor string) ([]bson.M, *string) {
	start := 0
	cursor = strings.TrimSpace(cursor)
	if cursor != "" {
		var parsed map[string]string
		if json.Unmarshal([]byte(cursor), &parsed) == nil {
			cursor = strings.TrimSpace(parsed["id"])
		}
		for i, r := range rows {
			if listSource(r) == cursor {
				start = i + 1
				break
			}
		}
	}
	end := min(len(rows), start+max(1, limit))
	page := rows[start:end]
	if end >= len(rows) || len(page) == 0 {
		return page, nil
	}
	data, _ := json.Marshal(map[string]string{"id": listSource(page[len(page)-1])})
	next := string(data)
	return page, &next
}

func newEventList(user bson.M, reads EventListReads) *eventList {
	return &eventList{MappingContext: mapper.MappingContext{Viewer: user}, uid: memberText(user, "userId"), reads: reads}
}

func (reads EventListReads) List(ctx context.Context, db *mongo.Database, user bson.M, kind string, limit *int32, cursor string) (any, error) {
	paged := limit != nil || strings.TrimSpace(cursor) != ""
	l := newEventList(user, reads)
	if err := l.load(ctx, db, kind, paged); err != nil {
		return nil, err
	}
	var rows []bson.M
	switch kind {
	case "my-events":
		rows = l.hosting(false)
	case "invitations":
		var err error
		rows, err = l.invitations(ctx, db)
		if err != nil {
			return nil, err
		}
	default:
		rows = l.userRows(kind)
	}
	slices.SortStableFunc(rows, eventOrder)
	if !paged {
		return mapEvents(l.MappingContext, rows)
	}
	size := 12
	if limit != nil {
		size = int(*limit)
	}
	if kind == "invitations" || kind == "my-events" {
		if limit == nil {
			size = 10
		}
		now := time.Now().UnixMilli()
		rows = slices.DeleteFunc(rows, func(row bson.M) bool { return listEnd(row) < now })
	} else {
		size = min(100, size)
	}
	page, next := eventWindow(rows, size, cursor)
	details, err := l.details(ctx, db, page)
	if err != nil {
		return nil, err
	}
	return bson.M{"records": details, "total": len(rows), "nextCursor": next, "sortKeys": bson.M{}}, nil
}

func listEnd(row bson.M) int64 {
	if end := util.SortableDate(memberText(row, "endAtIso")); end > 0 {
		return end
	}
	return util.SortableDate(memberText(row, "startAtIso"))
}

func listParam(v *string) string {
	if v == nil {
		return ""
	}
	return strings.TrimSpace(*v)
}
func visibleInList(row bson.M, friends map[string]bool) bool {
	if !rootEvent(row) || StoredStatus(row) != "A" {
		return false
	}
	switch memberText(row, "visibility") {
	case "Invitation only":
		return false
	case "Friends only":
		return friends[memberText(row, "creatorUserId")]
	}
	return true
}

func (l *eventList) filtered(ctx context.Context, db *mongo.Database, q dto.EventsFilterRequest) ([]bson.M, error) {
	kind := listParam(q.Filter)
	if err := l.load(ctx, db, kind, true); err != nil {
		return nil, err
	}
	switch kind {
	case "my-events", "drafts":
		return l.hosting(kind == "drafts" || listParam(q.HostingPublicationFilter) == "drafts"), nil
	case "invitations":
		return l.invitations(ctx, db)
	case "trash":
		return l.userRows(kind), nil
	case "watchlist":
		if len(l.Watched) == 0 {
			return []bson.M{}, nil
		}
		friends, err := (accounts.FriendshipFacts{DB: db}).LoadFriendIDs(ctx, l.uid)
		if err != nil {
			return nil, err
		}
		rows := []bson.M{}
		for _, r := range l.rows {
			if l.Watched[listSource(r)] && visibleInList(r, friends) {
				rows = append(rows, r)
			}
		}
		return preferredListRows(rows), nil
	}
	rows := l.userRows("items")
	var ticketed []string
	for _, r := range rows {
		if r["ticketing"] == true {
			ticketed = append(ticketed, listSource(r))
		}
	}
	unpaid, err := l.reads.PendingJoins(ctx, db, l.uid, util.DistinctIDs(ticketed))
	if err != nil {
		return nil, err
	}
	active, pending := []bson.M{}, []bson.M{}
	for _, r := range rows {
		if l.admin(r) || r["status"] == "T" {
			continue
		}
		id := listSource(r)
		state := l.Membership[id]
		waiting := false
		switch {
		case state == "pending":
			if slices.Contains(l.memberIDs(r, "invitedMemberUserIds"), l.uid) {
				continue
			}
			waiting = true
		case state == "accepted" || slices.Contains(l.memberIDs(r, "acceptedMemberUserIds"), l.uid):
			waiting = r["ticketing"] == true && unpaid[id]
		case slices.Contains(l.memberIDs(r, "pendingRequestMemberUserIds"), l.uid):
			waiting = true
		default:
			continue
		}
		if waiting || r["status"] == "UR" || r["status"] == "B" {
			pending = append(pending, r)
		} else {
			active = append(active, r)
		}
	}
	if kind == "pending" {
		for _, r := range l.hosting(false) {
			if r["status"] == "UR" || r["status"] == "B" {
				pending = append(pending, r)
			}
		}
		return pending, nil
	}
	if kind == "all" {
		invitations, err := l.invitations(ctx, db)
		if err != nil {
			return nil, err
		}
		union := slices.Concat(active, pending, invitations, l.hosting(false))
		seen := map[string]bool{}
		return slices.DeleteFunc(union, func(r bson.M) bool {
			id := listSource(r)
			if seen[id] {
				return true
			}
			seen[id] = true
			return false
		}), nil
	}
	return active, nil
}

type eventSortKey struct {
	start, day int64
	distance   int
	boost      float64
	id         string
}

func listSortKey(row, viewer bson.M) eventSortKey {
	start := util.SortableDate(memberText(row, "startAtIso"))
	return eventSortKey{start: start, day: max(0, start) / 86400000 * 86400000, distance: mapper.SortDistance(viewer, row), boost: max(0, mapper.ListNumber(row, "boost")), id: listSource(row)}
}

func (reads EventListReads) Filter(ctx context.Context, db *mongo.Database, user bson.M, q dto.EventsFilterRequest) (bson.M, error) {
	l := newEventList(user, reads)
	rows, err := l.filtered(ctx, db, q)
	if err != nil {
		return nil, err
	}
	view, secondary := listParam(q.View), listParam(q.SecondaryFilter)
	calendar := view == "week" || view == "month"
	distance := view == "distance" || listParam(q.Sort) == "distance"
	relevant, past := secondary == "relevant", secondary == "past"
	lower, upper := util.SortableDate(listParam(q.RangeStart)), util.SortableDate(listParam(q.RangeEnd))
	if upper > 0 && len(listParam(q.RangeEnd)) == 10 {
		upper += 86400000 - 1
	}
	ranged := calendar && lower > 0 && lower <= upper
	now := time.Now().UnixMilli()
	type projection struct {
		row bson.M
		key eventSortKey
	}
	sorted := make([]projection, 0, len(rows))
	for _, r := range rows {
		if listParam(q.CampaignID) != "" && r["campaignId"] != *q.CampaignID {
			continue
		}
		end := listEnd(r)
		if (end < now) != past {
			continue
		}
		key := listSortKey(r, user)
		if ranged && (key.start > upper || end < lower) {
			continue
		}
		sorted = append(sorted, projection{r, key})
	}
	slices.SortStableFunc(sorted, func(x, y projection) int {
		a, b := x.key, y.key
		if distance {
			if d := cmp.Compare(a.distance, b.distance); d != 0 {
				return d
			}
		} else if d := cmp.Compare(a.day, b.day); d != 0 {
			if past {
				return -d
			}
			return d
		}
		if relevant {
			if d := cmp.Compare(b.boost, a.boost); d != 0 {
				return d
			}
		}
		if d := cmp.Compare(a.start, b.start); d != 0 {
			if distance || relevant || past {
				return -d
			}
			return d
		}
		return strings.Compare(a.id, b.id)
	})
	rows = rows[:0]
	for _, p := range sorted {
		rows = append(rows, p.row)
	}
	page := rows
	var next *string
	if !calendar {
		size := 10
		if q.Limit != nil {
			size = int(*q.Limit)
		}
		page, next = eventWindow(rows, size, listParam(q.Cursor))
	}
	details, err := l.details(ctx, db, page)
	if err != nil {
		return nil, err
	}
	l.PendingReasons = map[string]string{}
	for _, item := range details {
		if item.ID != nil && item.PendingReason != nil {
			l.PendingReasons[*item.ID] = *item.PendingReason
		}
	}
	cards, err := mapEvents(l.MappingContext, page)
	if err != nil {
		return nil, err
	}
	return bson.M{"records": cards, "total": len(rows), "nextCursor": next, "items": details}, nil
}

func (l *eventList) loadMembership(ctx context.Context, db *mongo.Database, deleted bool) error {
	return l.loadMembershipFor(ctx, db, deleted, nil)
}
func (l *eventList) loadMembershipFor(ctx context.Context, db *mongo.Database, deleted bool, ids []string) error {
	filter := bson.M{"ownerType": "event", "userId": l.uid}
	if ids != nil {
		filter["ownerId"] = bson.M{"$in": ids}
	}
	memberships, err := store.Find[bson.M](ctx, db.Collection("activityMembers"), filter, options.Find().SetProjection(bson.M{"ownerId": 1, "status": 1}))
	if err != nil {
		return err
	}
	l.Membership = map[string]string{}
	for _, m := range memberships {
		s, id := memberStatus(m), memberText(m, "ownerId")
		if id != "" && (s == "accepted" || s == "pending" || s == "I" || deleted && s == "deleted") {
			l.Membership[id] = s
		}
	}
	return nil
}
func (l *eventList) loadWatches(ctx context.Context, db *mongo.Database) error {
	watched, err := store.Find[bson.M](ctx, db.Collection(subscriptions), bson.M{"userId": l.uid}, options.Find().SetProjection(bson.M{"eventId": 1}))
	if err != nil {
		return err
	}
	l.Watched = map[string]bool{}
	for _, w := range watched {
		if id := memberText(w, "eventId"); id != "" {
			l.Watched[id] = true
		}
	}
	return nil
}

func explorePaged(q dto.EventsExploreQuery) bool {
	return q.Limit != nil || q.FriendsOnly != nil || q.OpenSpotsOnly != nil || listParam(q.Order) != "" || listParam(q.View) != "" || listParam(q.Cursor) != "" || listParam(q.Mode) != "" || listParam(q.Topic) != "" || q.ExcludedSourceIDs != nil && len(*q.ExcludedSourceIDs) > 0
}

func (l *eventList) exploreRows(ctx context.Context, db *mongo.Database, paged, followed bool) ([]bson.M, map[string]bool, error) {
	q := bson.M{"status": "A", "generated": bson.M{"$ne": true}, "sourceId": bson.M{"$exists": true, "$ne": ""}}
	rows, err := l.find(ctx, db, q, paged)
	if err != nil {
		return nil, nil, err
	}
	rows = slices.DeleteFunc(rows, func(row bson.M) bool { return !rootEvent(row) })
	if err = l.loadMembership(ctx, db, false); err != nil {
		return nil, nil, err
	}
	if err = l.loadWatches(ctx, db); err != nil {
		return nil, nil, err
	}
	l.Checkout, l.PendingReasons, err = l.reads.CardStates(ctx, db, l.uid, listIDs(rows))
	if err != nil {
		return nil, nil, err
	}
	friends, err := (accounts.FriendshipFacts{DB: db}).LoadFriendIDs(ctx, l.uid)
	if err != nil {
		return nil, nil, err
	}
	managed := map[string]bool{}
	if !followed {
		direct, err := store.Find[bson.M](ctx, db.Collection("events"), bson.M{"admins": l.uid, "workspaceGroupId": l.Viewer["workspaceGroupId"], "generated": bson.M{"$ne": true}}, options.Find().SetProjection(bson.M{"sourceId": 1}))
		if err != nil {
			return nil, nil, err
		}
		for _, r := range direct {
			managed[listSource(r)] = true
		}
	}
	preferred := map[string]bson.M{}
	for _, r := range rows {
		id := listSource(r)
		if memberText(r, "creatorUserId") == l.uid || !visibleInList(r, friends) {
			continue
		}
		if !followed && (managed[id] || l.Membership[id] != "") && l.Checkout[id] == "" {
			continue
		}
		if old := preferred[id]; old == nil || accounts.Count(r["activity"]) >= accounts.Count(old["activity"]) {
			preferred[id] = r
		}
	}
	return slices.Collect(maps.Values(preferred)), friends, nil
}

func exploreKey(r, viewer bson.M, weights map[string]float64, now int64, order string, distance bool) [4]int64 {
	k := listSortKey(r, viewer)
	gap := int64(math.Abs(math.Floor(max(0, mapper.ListNumber(r, "affinity"))) - math.Round(max(0, mapper.ListNumber(viewer, "affinity")))))
	owner := cmp.Or(memberText(r, "creatorUserId"), memberText(r, "ownerUserId"))
	score := mapper.ListNumber(r, "boost") + weights[owner]*100 - float64(gap)/10000
	rank := -int64(math.Floor(score*1000000 + 0.5))
	rating := -int64(math.Round(max(0, mapper.ListNumber(r, "rating")) * 100))
	past := int64(0)
	if listEnd(r) < now {
		past = 1
	}
	d := int64(k.distance)
	if distance {
		switch order {
		case "past-events":
			return [4]int64{d, 1 - past, -k.start, gap}
		case "top-rated":
			return [4]int64{d, past, rating, k.start}
		case "most-relevant":
			return [4]int64{d, past, rank, k.start}
		default:
			return [4]int64{d, past, k.start, gap}
		}
	}
	switch order {
	case "past-events":
		return [4]int64{1 - past, -k.day, -k.start, d}
	case "nearby":
		return [4]int64{past, k.day, d, k.start}
	case "top-rated":
		return [4]int64{past, k.day, rating, k.start}
	case "most-relevant":
		return [4]int64{past, k.day, rank, k.start}
	default:
		return [4]int64{past, k.day, k.start, d}
	}
}

func (reads EventListReads) Explore(ctx context.Context, db *mongo.Database, user bson.M, q dto.EventsExploreQuery) (any, int) {
	mode := listParam(q.Mode)
	if mode != "" && !slices.Contains([]string{"Casual", "Tournament", "Mingle"}, mode) {
		return nil, 400
	}
	paged := explorePaged(q)
	followed := paged && q.FollowedOnly != nil && *q.FollowedOnly
	l := newEventList(user, reads)
	rows, friends, err := l.exploreRows(ctx, db, paged, followed)
	if err != nil {
		return nil, 503
	}
	if !paged {
		slices.SortStableFunc(rows, eventOrder)
		out, err := mapEvents(l.MappingContext, rows)
		if err != nil {
			return nil, 503
		}
		return out, 200
	}
	topic, order := topics.NormalizeTopic(listParam(q.Topic)), listParam(q.Order)
	distance := listParam(q.View) == "distance"
	excluded := map[string]bool{}
	if q.ExcludedSourceIDs != nil {
		for _, id := range *q.ExcludedSourceIDs {
			excluded[strings.TrimSpace(id)] = true
		}
	}
	var weights map[string]float64
	if order == "most-relevant" {
		weights, err = reads.Weights(ctx, db, l.uid)
		if err != nil {
			return nil, 503
		}
	}
	organizers := map[string]bool{}
	if followed {
		state, _ := user["following"].(bson.M)
		for _, id := range accounts.ProfileStrings(state["organizerIds"]) {
			organizers[id] = true
		}
	}
	now := time.Now()
	keys := map[string][4]int64{}
	rows = slices.DeleteFunc(rows, func(r bson.M) bool {
		id, creator := listSource(r), memberText(r, "creatorUserId")
		if excluded[id] || mode != "" && mapper.EventMode(memberText(r, "mode")) != mode {
			return true
		}
		if followed && (!organizers[creator] || profiles.FollowingBoundary(r, l.uid, friends, now) == nil) {
			return true
		}
		if q.FriendsOnly != nil && *q.FriendsOnly && !friends[creator] && !slices.ContainsFunc(accounts.ProfileStrings(r["acceptedMemberUserIds"]), func(s string) bool { return friends[s] }) {
			return true
		}
		if q.OpenSpotsOnly != nil && *q.OpenSpotsOnly && recordFull(r) {
			return true
		}
		if topic != "" && !slices.ContainsFunc(accounts.ProfileStrings(r["topics"]), func(t string) bool { return topics.NormalizeTopic(t) == topic }) {
			return true
		}
		keys[id] = exploreKey(r, user, weights, now.UnixMilli(), order, distance)
		return false
	})
	slices.SortStableFunc(rows, func(a, b bson.M) int {
		left, right := keys[listSource(a)], keys[listSource(b)]
		if d := slices.Compare(left[:], right[:]); d != 0 {
			return d
		}
		return strings.Compare(listSource(a), listSource(b))
	})
	size := 10
	if q.Limit != nil {
		size = int(*q.Limit)
	}
	page, next := eventWindow(rows, size, listParam(q.Cursor))
	pageKeys := map[string][4]int64{}
	for _, row := range page {
		id := listSource(row)
		pageKeys[id] = keys[id]
	}
	records, err := mapEvents(l.MappingContext, page)
	if err != nil {
		return nil, 503
	}
	return bson.M{"records": records, "total": len(rows), "nextCursor": next, "sortKeys": pageKeys}, 200
}

// Expand upcoming occurrences before reading membership so accepted slots are scoped to their own roster.
func calendarItems(ctx context.Context, db *mongo.Database, user bson.M, now time.Time) ([]dto.Event, error) {
	l := newEventList(user, EventListReads{})
	if err := l.load(ctx, db, "calendar", false); err != nil {
		return nil, err
	}
	parents := slices.DeleteFunc(preferredListRows(l.rows), func(row bson.M) bool { return !slotParent(row) || !calendarActive(row) })
	stored := map[string]bson.M{}
	if len(parents) > 0 {
		slots, err := l.find(ctx, db, bson.M{"parentEventId": bson.M{"$in": listIDs(parents)}}, false)
		if err != nil {
			return nil, err
		}
		for _, row := range preferredListRows(slots) {
			if !strings.EqualFold(memberText(row, "eventType"), "tournament-room") {
				stored[listSource(row)] = row
			}
		}
	}
	var candidates []bson.M
	size := int32(240)
	for _, parent := range parents {
		id := listSource(parent)
		d, err := mapper.EventDetail(parent, false, "A", false)
		if err != nil {
			return nil, err
		}
		q := dto.EventSubEventsQuery{UserID: l.uid, EventID: id, Order: "upcoming", PageSize: &size}
		for {
			query, _ := mapper.NewSlotQuery(q, now)
			page := query.Page(id, d)
			for _, slot := range page.Slots {
				sid := listParam(slot.SlotSourceID)
				if sid == "" {
					continue
				}
				data := stored[sid]
				if data == nil {
					data = parent
				}
				row := bson.M{"sourceId": sid, "parentEventId": id, "eventType": "slot", "startAtIso": slot.StartAt, "endAtIso": slot.EndAt, "organizerUserId": cmp.Or(memberText(parent, "organizerUserId"), memberText(parent, "creatorUserId"))}
				for _, key := range []string{"status", "moderationStatus", "cancelledAtIso", "creatorUserId", "ownerUserId", "title", "location", "admins"} {
					row[key] = data[key]
				}
				candidates = append(candidates, row)
			}
			if q.Cursor = listParam(page.NextCursor); q.Cursor == "" {
				break
			}
		}
	}
	l.rows = append(l.rows, candidates...)
	if err := l.snapshots(ctx, db); err != nil {
		return nil, err
	}
	for _, row := range l.userRows("items") {
		if row["slotsEnabled"] != true {
			candidates = append(candidates, row)
		}
	}
	slices.SortStableFunc(candidates, eventOrder)
	return mapEvents(l.MappingContext, candidates)
}
