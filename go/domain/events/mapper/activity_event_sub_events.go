package mapper

import (
	"cmp"
	"container/heap"
	"fmt"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	shared "github.com/fssrepository/myscoutee-server/go/common/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/events/algorithm"
	"github.com/fssrepository/myscoutee-server/go/domain/events/document"
	"github.com/fssrepository/myscoutee-server/go/domain/events/dto"
	"go.mongodb.org/mongo-driver/v2/bson"
	"maps"
	"slices"
	"strconv"
	"strings"
	"time"
)

// All slot templates and query bounds use the UTC wall clock.
func SlotOccurrenceStarts(frequency string, template, from, to time.Time) []time.Time {
	template, from, to = template.UTC(), from.UTC(), to.UTC()
	freq := strings.ToLower(strings.TrimSpace(frequency))
	if freq == "" || freq == "one-time" || freq == "custom" {
		if !template.Before(from) && !template.After(to) {
			return []time.Time{template}
		}
		return nil
	}
	day := time.Date(from.Year(), from.Month(), from.Day(), template.Hour(), template.Minute(), template.Second(), template.Nanosecond(), time.UTC)
	var result []time.Time
	for ; !day.After(to); day = day.AddDate(0, 0, 1) {
		if day.Before(from) {
			continue
		}
		match := false
		switch freq {
		case "daily":
			match = true
		case "weekly":
			match = day.Weekday() == template.Weekday()
		case "bi-weekly", "biweekly":
			match = !day.Before(template) && (day.Unix()-template.Unix())%(14*86400) == 0
		case "yearly", "annual", "annually", "monthly":
			last := time.Date(day.Year(), day.Month()+1, 0, 0, 0, 0, 0, time.UTC).Day()
			match = (freq == "monthly" || template.Month() == day.Month()) && day.Day() == min(template.Day(), last)
		default:
			return nil
		}
		if match {
			result = append(result, day)
		}
	}
	return result
}
func SlotAnchorDate(start, template, parent time.Time) string {
	return start.UTC().Add(-template.Sub(parent).Truncate(time.Minute)).Format(time.DateOnly)
}

func value[T any](p *T) T {
	if p != nil {
		return *p
	}
	var zero T
	return zero
}
func bounded(p *int32, minimum, maximum, fallback int32) int32 {
	if p == nil {
		return fallback
	}
	return min(maximum, max(minimum, *p))
}
func slotDefinitions(parent *dto.EventDetail, template *shared.EventSlotTemplate) []shared.SubEventDefinition {
	if !parent.SubEventsEnabled {
		return nil
	}
	if parent.Mode != "Mingle" {
		if template != nil && len(template.SubEventDefinitions) > 0 {
			return template.SubEventDefinitions
		}
		return parent.SubEventDefinitions
	}
	m := value(parent.MingleConfiguration)
	size := bounded(m.GroupSize, 2, 20, 4)
	rounds := bounded(m.PlannedRounds, 1, 100, 4)
	minutes := bounded(m.RoundDurationMinutes, 1, 240, 20)
	pause := bounded(m.BreakDurationMinutes, 0, 60, 5)
	out := make([]shared.SubEventDefinition, rounds)
	for i := range out {
		offset := pause
		if i == 0 {
			offset = 0
		}
		n := strconv.Itoa(i + 1)
		out[i] = shared.SubEventDefinition{ID: new("mingle-round-" + n), Name: new("Round " + n), Description: new("Table assignment round"), Timing: new("After"), OffsetMinutes: &offset, DurationMinutes: &minutes, Location: new(""), TournamentGroupCapacityMin: &size, TournamentGroupCapacityMax: &size, Optional: new(false), CapacityMin: new(int32(0)), CapacityMax: new(int32(0)), Icon: new("table_restaurant")}
	}
	return out
}

type stageEntry struct {
	definition              shared.SubEventDefinition
	id                      string
	start, duration, groups int32
	tournament              bool
}

func stageTimeline(items []shared.SubEventDefinition, capacity int32) ([]stageEntry, int64) {
	entries := make([]stageEntry, 0, len(items))
	var start, end int32
	var minutes int64
	for i, d := range items {
		offset := max(0, value(d.OffsetMinutes))
		duration := max(0, value(d.DurationMinutes))
		switch strings.ToLower(strings.TrimSpace(value(d.Timing))) {
		case "before", "after":
			start = end + offset
		default:
			start += offset
		}
		end = start + duration
		minutes = max(minutes, int64(start)+int64(duration))
		low, high, leader := value(d.TournamentGroupCapacityMin), value(d.TournamentGroupCapacityMax), value(d.TournamentLeaderboardType)
		tournament := !value(d.Optional) && (low > 0 || high > 0 || leader == "Score" || leader == "Fifa")
		groups := algorithm.CountForIncoming(low, high, capacity, value(d.CapacityMax))
		if tournament && groups > 0 {
			capacity = groups * max(0, value(d.TournamentAdvancePerGroup))
		}
		id := strings.TrimSpace(value(d.ID))
		if id == "" {
			id = "subevent-" + strconv.Itoa(i+1)
		}
		entries = append(entries, stageEntry{d, id, start, duration, groups, tournament})
	}
	return entries, minutes
}

func slotDate(s string) time.Time {
	for _, layout := range []string{time.RFC3339Nano, "2006-01-02T15:04:05", "2006-01-02T15:04", time.DateOnly} {
		if t, err := time.Parse(layout, strings.TrimSpace(s)); err == nil {
			return t.UTC()
		}
	}
	return time.Time{}
}

func emptyStage() shared.SubEventItem {
	zero := int32(0)
	return shared.SubEventItem{MembersAccepted: &zero, MembersPending: &zero, CarsPending: &zero, AccommodationPending: &zero, SuppliesPending: &zero, CarsAccepted: &zero, AccommodationAccepted: &zero, SuppliesAccepted: &zero, Groups: []shared.SubEventGroupItem{}}
}
func stageItems(entries []stageEntry, start time.Time) []shared.SubEventItem {
	if start.IsZero() {
		start = time.Now()
	}
	out := make([]shared.SubEventItem, len(entries))
	for i, e := range entries {
		d := e.definition
		ms := start.UnixMilli() + int64(e.start)*60000
		item := emptyStage()
		item.ID, item.Name, item.Description = &e.id, d.Name, d.Description
		item.StartAt, item.EndAt = new(util.ISO(time.UnixMilli(ms))), new(util.ISO(time.UnixMilli(ms+int64(e.duration)*60000)))
		item.Location, item.Optional, item.Pricing = d.Location, d.Optional, d.Pricing
		item.CapacityMin, item.CapacityMax = d.CapacityMin, d.CapacityMax
		item.TournamentGroupCapacityMin, item.TournamentGroupCapacityMax = d.TournamentGroupCapacityMin, d.TournamentGroupCapacityMax
		item.TournamentLeaderboardType, item.TournamentAdvancePerGroup = d.TournamentLeaderboardType, d.TournamentAdvancePerGroup
		item.SlotStartOffsetMinutes, item.SlotDurationMinutes, item.GroupsCount = &e.start, &e.duration, &e.groups
		if e.tournament {
			item.StageStatus = new("RS")
			item.StageStatusReason = new("awaiting-tournament-start")
		}
		out[i] = item
	}
	return out
}

func MainEventItem(parent *dto.EventDetail, eventID, sourceID, from, to string) shared.SubEventItem {
	item := emptyStage()
	item.ID = new("main-event:" + sourceID)
	item.Name, item.Description, item.Location = &parent.Title, &parent.Subtitle, &parent.Location
	item.StartAt, item.EndAt = &from, &to
	item.CreatedByUserID = &parent.CreatorUserID
	item.Optional, item.Pricing = new(false), parent.Pricing
	if parent.CapacityMin != nil {
		item.CapacityMin = new(int32(*parent.CapacityMin))
	}
	if parent.CapacityMax != nil {
		item.CapacityMax = new(int32(*parent.CapacityMax))
	}
	item.MembersAccepted, item.MembersPending = new(int32(parent.AcceptedMembers)), new(int32(parent.PendingMembers))
	item.GroupsCount, item.GroupsPending = new(int32(0)), new(int32(0))
	item.RuntimeKind, item.EventID = new("MAIN_EVENT"), &eventID
	return item
}
func populateSlot(slot *dto.EventSubEventsSlot, parent *dto.EventDetail, timeline []stageEntry) {
	start := slotDate(slot.StartAt)
	slot.SubEventItems = stageItems(timeline, start)
	if len(slot.SubEventItems) == 0 && value(slot.SlotSourceID) != "" {
		from := cmp.Or(slot.StartAt, parent.StartAtISO)
		to := cmp.Or(slot.EndAt, parent.EndAtISO, from)
		item := MainEventItem(parent, slot.ParentEventID, *slot.SlotSourceID, from, to)
		var duration int64
		if a, b := slotDate(from), slotDate(to); !a.IsZero() && !b.IsZero() {
			duration = min(2147483647, max(0, (b.UnixMilli()-a.UnixMilli())/60000))
		}
		item.SlotStartOffsetMinutes, item.SlotDurationMinutes = new(int32(0)), new(int32(duration))
		slot.SubEventItems = append(slot.SubEventItems, item)
	}
}

func templateSlot(parent *dto.EventDetail, id string, template *shared.EventSlotTemplate, timeline []stageEntry, start, end time.Time) dto.EventSubEventsSlot {
	key := strings.TrimSpace(value(template.ID))
	source := id + ":slot:" + key + ":" + util.ISO(start)
	timeframe := fmt.Sprintf("%s · %02d:%02d - %02d:%02d", start.Format(time.DateOnly), start.Hour(), start.Minute(), end.Hour(), end.Minute())
	slot := dto.EventSubEventsSlot{ID: source, ParentEventID: id, SlotSourceID: &source, SlotTemplateID: &key, Title: &parent.Title, Timeframe: &timeframe, StartAt: util.ISO(start), EndAt: util.ISO(end)}
	populateSlot(&slot, parent, timeline)
	return slot
}

type SlotQuery struct {
	Query                    dto.EventSubEventsQuery
	Calendar, Past           bool
	first, last, from, until time.Time
	zone                     *time.Location
	now                      time.Time
}

func civilDate(t time.Time) time.Time {
	if t.IsZero() {
		return t
	}
	return time.Date(t.Year(), t.Month(), t.Day(), 0, 0, 0, 0, time.UTC)
}
func NewSlotQuery(q dto.EventSubEventsQuery, now time.Time) (SlotQuery, bool) {
	s := SlotQuery{Query: q, Calendar: q.CalendarCellLimit != nil && (q.View == "month" || q.View == "week"), Past: strings.EqualFold(strings.TrimSpace(q.Order), "past"), first: civilDate(slotDate(q.RangeStart)), last: civilDate(slotDate(q.RangeEnd)), now: now.UTC().Truncate(time.Millisecond)}
	if s.Calendar && (s.first.IsZero() || s.last.Before(s.first) || s.last.Sub(s.first) >= 42*24*time.Hour || *q.CalendarCellLimit < 1 || *q.CalendarCellLimit > 20) {
		return s, false
	}
	if s.first.IsZero() && s.last.IsZero() {
		return s, true
	}
	name := strings.TrimSpace(q.CalendarTimeZone)
	zone, err := time.LoadLocation(cmp.Or(name, "UTC"))
	if err != nil || name == "Local" {
		return s, false
	}
	s.zone = zone
	if !s.first.IsZero() {
		s.from = util.ResolveLocalTime(s.first, zone, nil).UTC()
	}
	if !s.last.IsZero() {
		s.until = util.ResolveLocalTime(s.last.AddDate(0, 0, 1), zone, nil).UTC().Add(-time.Millisecond)
	}
	return s, true
}
func (s SlotQuery) matches(start, end time.Time) bool {
	if end.IsZero() || end.UnixMilli() <= 0 {
		end = start
	}
	return !end.IsZero() && end.UnixMilli() > 0 && s.Past == (!end.Truncate(time.Millisecond).After(s.now)) && (s.from.IsZero() || !end.Before(s.from)) && (s.until.IsZero() || !start.IsZero() && !start.After(s.until))
}
func (s SlotQuery) Overlaps(slot dto.EventSubEventsSlot) bool {
	from, to := slotDate(slot.StartAt), slotDate(slot.EndAt)
	return !from.IsZero() && (s.until.IsZero() || !from.After(s.until)) && (s.from.IsZero() || to.After(s.from) || !to.After(from) && !from.Before(s.from))
}

// Compact only after participant filtering. A slot spanning a busy cell and
// a sparse one still needs its detailed record for the sparse cell.
func (s SlotQuery) Compact(slots []dto.EventSubEventsSlot) ([]dto.EventSubEventsSlot, []dto.EventSubEventsCalendarCell) {
	cells := []dto.EventSubEventsCalendarCell{}
	if !s.Calendar {
		return slots, cells
	}
	type span struct {
		id         string
		start, end time.Time
	}
	ranges := make([]span, 0, len(slots))
	for _, slot := range slots {
		if from := slotDate(slot.StartAt); !from.IsZero() {
			ranges = append(ranges, span{slot.ID, from, slotDate(slot.EndAt)})
		}
	}
	detailed := map[string]bool{}
	step := 24 * time.Hour
	if s.Query.View == "week" {
		step = time.Hour
	}
	for wall := s.first; wall.Before(s.last.AddDate(0, 0, 1)); wall = wall.Add(step) {
		start, end := util.ResolveLocalTime(wall, s.zone, nil), util.ResolveLocalTime(wall.Add(step), s.zone, nil)
		if !end.After(start) {
			continue
		}
		matches := []string{}
		for _, v := range ranges {
			if v.start.Before(end) && (v.end.After(start) || !v.end.After(v.start) && !v.start.Before(start)) {
				matches = append(matches, v.id)
			}
		}
		if len(matches) > int(*s.Query.CalendarCellLimit) {
			cells = append(cells, dto.EventSubEventsCalendarCell{StartAt: util.ISO(start), EndAt: util.ISO(end), Count: len(matches)})
		} else {
			for _, id := range matches {
				detailed[id] = true
			}
		}
	}
	out := slots[:0]
	for _, slot := range slots {
		if detailed[slot.ID] {
			out = append(out, slot)
		}
	}
	return out, cells
}

// Advance from the original template so month-end dates do not drift.
type recurrence struct {
	start        time.Time
	days, months int
}

func recurrenceFor(frequency string, start time.Time) recurrence {
	r := recurrence{start: start}
	switch strings.ToLower(strings.TrimSpace(frequency)) {
	case "daily":
		r.days = 1
	case "weekly":
		r.days = 7
	case "biweekly", "bi-weekly":
		r.days = 14
	case "monthly":
		r.months = 1
	case "yearly", "annual", "annually":
		r.months = 12
	}
	return r
}
func (r recurrence) at(index int) time.Time {
	if r.months == 0 {
		return r.start.AddDate(0, 0, r.days*index)
	}
	first := r.start.AddDate(0, r.months*index, 1-r.start.Day())
	last := first.AddDate(0, 1, -1).Day()
	return first.AddDate(0, 0, min(r.start.Day(), last)-1)
}
func (r recurrence) index(target time.Time, after bool) int {
	i := 0
	if r.days != 0 {
		days := (civilDate(target).Unix() - civilDate(r.start).Unix()) / 86400
		i = int(days) / r.days
	} else if r.months != 0 {
		i = ((target.Year()-r.start.Year())*12 + int(target.Month()-r.start.Month())) / r.months
	}
	if r.days == 14 {
		i = max(i, 0)
	}
	t := r.at(i)
	if after && t.Before(target) {
		i++
	}
	if !after && t.After(target) {
		i--
	}
	return i
}

type occurrencePlan struct {
	recurrence
	template    *shared.EventSlotTemplate
	timeline    []stageEntry
	duration    int64
	first, last int
	removed     map[int]bool
	override    bool
}

func (p *occurrencePlan) exclude(dates map[time.Time]bool, parent time.Time) {
	if len(dates) == 0 {
		return
	}
	p.removed = make(map[int]bool)
	shift := (p.start.Unix() - parent.Unix()) / 60
	for day := range dates {
		target := day.Add(parent.Sub(civilDate(parent))).AddDate(0, 0, int(shift/1440)).Add(time.Duration(shift%1440) * time.Minute)
		i := p.index(target, true)
		for j := max(p.first, i-1); j <= min(p.last, i+1); j++ {
			if SlotAnchorDate(p.at(j), p.start, parent) == day.Format(time.DateOnly) {
				p.removed[j] = true
			}
		}
	}
}

func durationMinutes(r recurrence, minutes int64, from, until time.Time) int64 {
	if minutes > 0 || !until.After(from) {
		return minutes
	}
	if r.days == 0 && r.months == 0 {
		return max(0, (until.UnixMilli()-r.start.UnixMilli())/60000)
	}
	n := int64((until.Sub(civilDate(until)) - from.Sub(civilDate(from))) / time.Minute)
	if n <= 0 {
		n += 1440
	}
	return n
}
func moveMinutes(t time.Time, minutes int64) time.Time {
	return t.AddDate(0, 0, int(minutes/1440)).Add(time.Duration(minutes%1440) * time.Minute)
}

func (s SlotQuery) plans(parent *dto.EventDetail) []occurrencePlan {
	from, until := slotDate(parent.StartAtISO), slotDate(parent.EndAtISO)
	if from.IsZero() || until.Before(from) {
		return nil
	}
	dates := map[time.Time]bool{}
	for _, t := range parent.SlotTemplates {
		if d := civilDate(slotDate(value(t.OverrideDate))); !d.IsZero() {
			dates[d] = true
		}
	}
	var plans []occurrencePlan
	for i := range parent.SlotTemplates {
		t := &parent.SlotTemplates[i]
		start := slotDate(value(t.StartAt))
		if value(t.Closed) || start.IsZero() {
			continue
		}
		timeline, minutes := stageTimeline(slotDefinitions(parent, t), int32(value(parent.CapacityMax)))
		r := recurrenceFor(parent.Frequency, start)
		duration := durationMinutes(r, minutes, from, until)
		p := occurrencePlan{recurrence: r, template: t, timeline: timeline, duration: duration, override: !slotDate(value(t.OverrideDate)).IsZero()}
		if p.override {
			end := moveMinutes(start, duration)
			if !start.Before(from) && !end.After(until) && s.matches(start, end) {
				plans = append(plans, p)
			}
			continue
		}
		lower, upper := from, moveMinutes(until, -duration)
		if !s.from.IsZero() {
			if a := moveMinutes(s.from, -duration); a.After(lower) {
				lower = a
			}
		}
		if !s.until.IsZero() && s.until.Before(upper) {
			upper = s.until
		}
		bound := moveMinutes(s.now, -duration)
		if s.Past {
			if bound.Before(upper) {
				upper = bound
			}
		} else if a := bound.Add(time.Nanosecond); a.After(lower) {
			lower = a
		}
		if upper.Before(lower) {
			continue
		}
		p.first, p.last = r.index(lower, true), r.index(upper, false)
		if p.last < p.first {
			continue
		}
		p.exclude(dates, from)
		plans = append(plans, p)
	}
	return plans
}

type occurrence struct {
	plan  *occurrencePlan
	index int
	start time.Time
	key   string
}
type occurrenceQueue struct {
	items     []occurrence
	direction int
}

func (q occurrenceQueue) Len() int { return len(q.items) }
func (q occurrenceQueue) Less(i, j int) bool {
	a, b := q.items[i], q.items[j]
	order := a.start.Compare(b.start)
	if order == 0 {
		order = cmp.Compare(a.key, b.key)
	}
	return order*q.direction < 0
}
func (q occurrenceQueue) Swap(i, j int) { q.items[i], q.items[j] = q.items[j], q.items[i] }
func (q *occurrenceQueue) Push(x any)   { q.items = append(q.items, x.(occurrence)) }
func (q *occurrenceQueue) Pop() any {
	n := len(q.items) - 1
	v := q.items[n]
	q.items = q.items[:n]
	return v
}
func (q *occurrenceQueue) offer(p *occurrencePlan, index int) {
	for index >= p.first && index <= p.last {
		if !p.removed[index] {
			key := ""
			if !p.override {
				key = strings.TrimSpace(value(p.template.ID))
			}
			heap.Push(q, occurrence{p, index, p.at(index), key})
			return
		}
		index += q.direction
	}
}
func (s SlotQuery) bounds(total int) (int, int) {
	size := int(bounded(s.Query.PageSize, 1, 240, 12))
	offset := max(0, int(s.Query.Page)) * size
	if n, err := strconv.ParseInt(strings.TrimSpace(s.Query.Cursor), 10, 32); err == nil {
		offset = max(0, int(n))
	}
	return min(total, offset), size
}

func (s SlotQuery) templatePage(id string, parent *dto.EventDetail, result *dto.EventSubEventsResult) {
	plans := s.plans(parent)
	q := occurrenceQueue{direction: 1}
	if s.Past {
		q.direction = -1
	}
	for i := range plans {
		p := &plans[i]
		result.Total = min(2147483647, result.Total+p.last-p.first+1-len(p.removed))
		if s.Past {
			q.offer(p, p.last)
		} else {
			q.offer(p, p.first)
		}
	}
	offset, size := s.bounds(result.Total)
	for pos := 0; q.Len() > 0 && len(result.Slots) < size; pos++ {
		cursor := heap.Pop(&q).(occurrence)
		p := cursor.plan
		if pos >= offset {
			result.Slots = append(result.Slots, templateSlot(parent, id, p.template, p.timeline, cursor.start, moveMinutes(cursor.start, p.duration)))
		}
		q.offer(p, cursor.index+q.direction)
	}
	if next := offset + len(result.Slots); next < result.Total {
		result.NextCursor = new(strconv.Itoa(next))
	}
}

func (s SlotQuery) Page(id string, parent *dto.EventDetail) dto.EventSubEventsResult {
	result := dto.EventSubEventsResult{Mode: parent.Mode, Slots: []dto.EventSubEventsSlot{}, CalendarCells: []dto.EventSubEventsCalendarCell{}}
	generated := parent.Generated || parent.ParentEventID != "" || strings.EqualFold(parent.EventType, "slot")
	if !generated && parent.SlotsEnabled && len(parent.SlotTemplates) > 0 {
		if s.Calendar {
			s.calendarSlots(id, parent, &result)
		} else {
			s.templatePage(id, parent, &result)
		}
	} else if s.matches(slotDate(parent.StartAtISO), slotDate(parent.EndAtISO)) {
		slot := dto.EventSubEventsSlot{ID: id + ":default", ParentEventID: id, StartAt: parent.StartAtISO, EndAt: parent.EndAtISO}
		definitions := slotDefinitions(parent, nil)
		if generated {
			slot.ID = cmp.Or(parent.ID, id+":slot")
			if parent.ID != "" {
				slot.SlotSourceID = &parent.ID
			}
			slot.SlotTemplateID, slot.Title, slot.Timeframe = &parent.SlotTemplateID, &parent.Title, &parent.Timeframe
			definitions = parent.SubEventDefinitions
		}
		if generated || len(definitions) > 0 {
			result.Total = 1
			if offset, _ := s.bounds(1); s.Calendar || offset == 0 {
				entries, _ := stageTimeline(definitions, int32(value(parent.CapacityMax)))
				populateSlot(&slot, parent, entries)
				result.Slots = append(result.Slots, slot)
			}
		}
	}
	if len(parent.SubEvents) > 0 {
		applyStageCounters(result.Slots, parent.SubEvents)
	}
	return result
}

func (s SlotQuery) calendarSlots(id string, parent *dto.EventDetail, result *dto.EventSubEventsResult) {
	plans := s.plans(parent)
	for _, overrides := range []bool{false, true} {
		for _, p := range plans {
			if p.override != overrides {
				continue
			}
			for index := p.first; index <= p.last; index++ {
				if p.removed[index] {
					continue
				}
				start := p.at(index)
				end := moveMinutes(start, p.duration)
				if !s.matches(start, end) {
					continue
				}
				result.Slots = append(result.Slots, templateSlot(parent, id, p.template, p.timeline, start, end))
			}
		}
	}
	result.Total = len(result.Slots)
}
func applyStageCounters(slots []dto.EventSubEventsSlot, items []shared.SubEventItem) {
	index := map[string]shared.SubEventItem{}
	for _, item := range items {
		if id := strings.TrimSpace(value(item.ID)); id != "" {
			index[id] = item
		}
	}
	for _, slot := range slots {
		for i := range slot.SubEventItems {
			item := &slot.SubEventItems[i]
			prior, ok := index[strings.TrimSpace(value(item.ID))]
			if !ok {
				continue
			}
			item.MembersAccepted = prior.MembersAccepted
			item.MembersPending = prior.MembersPending
			item.CarsPending = prior.CarsPending
			item.AccommodationPending = prior.AccommodationPending
			item.SuppliesPending = prior.SuppliesPending
			item.CarsAccepted = prior.CarsAccepted
			item.AccommodationAccepted = prior.AccommodationAccepted
			item.SuppliesAccepted = prior.SuppliesAccepted
			item.CarsCapacityMin = prior.CarsCapacityMin
			item.CarsCapacityMax = prior.CarsCapacityMax
			item.AccommodationCapacityMin = prior.AccommodationCapacityMin
			item.AccommodationCapacityMax = prior.AccommodationCapacityMax
			item.SuppliesCapacityMin = prior.SuppliesCapacityMin
			item.SuppliesCapacityMax = prior.SuppliesCapacityMax
			item.GroupsPending = prior.GroupsPending
		}
	}
}

func SlotOwner(slot *dto.EventSubEventsSlot) string {
	return cmp.Or(strings.TrimSpace(value(slot.SlotSourceID)), slot.ParentEventID, slot.ID)
}

func slotMetric(record bson.M, kind string, accepted, pending, minimum, maximum **int32) {
	count := func(v *int32) int32 { return max(0, value(v)) }
	a, p, lo, hi := count(*accepted), count(*pending), count(*minimum), count(*maximum)
	if record != nil {
		section := func(key string) bson.M { m, _ := record[key].(bson.M); return m }
		if metric, ok := section("resourceMetricsByType")[kind].(bson.M); ok {
			a, p = int32(accounts.Count(metric["accepted"])), int32(accounts.Count(metric["pending"]))
			lo, hi = int32(accounts.Count(metric["capacityMin"])), int32(accounts.Count(metric["capacityMax"]))
		} else {
			settings, _ := section("assetSettingsByType")[kind].(bson.M)
			ids := accounts.ProfileStrings(section("assetAssignmentIds")[kind])
			if len(ids) == 0 {
				ids = slices.Collect(maps.Keys(settings))
			}
			a, p, lo, hi = 0, 0, 0, 0
			for _, id := range util.DistinctIDs(ids) {
				cfg, _ := settings[id].(bson.M)
				lo += int32(accounts.Count(cfg["capacityMin"]))
				hi += int32(accounts.Count(cfg["capacityMax"]))
				if kind != "Supplies" {
					a++
					continue
				}
				entries, _ := section("supplyContributionEntriesByAssetId")[id].(bson.A)
				for _, raw := range entries {
					entry, _ := raw.(bson.M)
					a += int32(accounts.Count(entry["quantity"]))
				}
			}
		}
	}
	*accepted, *pending, *minimum, *maximum = &a, &p, &lo, &hi
}

func ApplySlotStates(slots []dto.EventSubEventsSlot, resources, states map[[2]string]bson.M) {
	for i := range slots {
		slot := &slots[i]
		owner := SlotOwner(slot)
		stages := make(bson.A, 0, len(slot.SubEventItems))
		for j := range slot.SubEventItems {
			item := &slot.SubEventItems[j]
			key := [2]string{owner, value(item.ID)}
			if value(item.RuntimeKind) == "MAIN_EVENT" {
				record := resources[key]
				slotMetric(record, "Transport", &item.CarsAccepted, &item.CarsPending, &item.CarsCapacityMin, &item.CarsCapacityMax)
				slotMetric(record, "Accommodation", &item.AccommodationAccepted, &item.AccommodationPending, &item.AccommodationCapacityMin, &item.AccommodationCapacityMax)
				slotMetric(record, "Supplies", &item.SuppliesAccepted, &item.SuppliesPending, &item.SuppliesCapacityMin, &item.SuppliesCapacityMax)
			}
			if state := states[key]; state != nil {
				update := func(k string, existing *string) *string {
					v, _ := state[k].(string)
					return new(cmp.Or(strings.TrimSpace(v), strings.TrimSpace(value(existing))))
				}
				if state["groupsCount"] != nil {
					item.GroupsCount = new(int32(accounts.Count(state["groupsCount"])))
				}
				if state["stageResultRevision"] != nil {
					item.StageResultRevision = new(int32(accounts.Count(state["stageResultRevision"])))
				}
				item.GroupsPending = new(max(0, value(item.GroupsPending)))
				item.StageStatus = update("stageStatus", item.StageStatus)
				item.StageStatusReason = update("stageStatusReason", item.StageStatusReason)
				item.StageStatusUpdatedAt = update("stageStatusUpdatedAt", item.StageStatusUpdatedAt)
				item.StageFinalizedAt = update("stageFinalizedAt", item.StageFinalizedAt)
				item.StageFinalizedByUserID = update("stageFinalizedByUserId", item.StageFinalizedByUserID)
			}
			stages = append(stages, bson.M{"id": value(item.ID), "name": value(item.Name), "optional": value(item.Optional), "stageStatus": value(item.StageStatus), "tournamentGroupCapacityMin": value(item.TournamentGroupCapacityMin), "tournamentGroupCapacityMax": value(item.TournamentGroupCapacityMax), "tournamentLeaderboardType": value(item.TournamentLeaderboardType)})
		}
		if stage := document.TournamentCurrentStage(stages); stage != nil {
			slot.CurrentStage = &shared.TournamentCurrentStage{ID: new(stage["id"].(string)), Name: new(stage["name"].(string)), StageNumber: new(int32(stage["stageNumber"].(int))), TotalStages: new(int32(stage["totalStages"].(int))), Status: new(stage["status"].(string))}
		}
	}
}

// Use the same timeline for stage commands and scheduling as for the list.
// Definitions remain the persisted source until stages are materialized.
func RuntimeStages(row bson.M) (bson.A, error) {
	if stages, _ := row["subEvents"].(bson.A); len(stages) > 0 {
		return stages, nil
	}
	if defs, _ := row["subEventDefinitions"].(bson.A); len(defs) == 0 || row["subEventsEnabled"] == false {
		return nil, nil
	}
	parent, err := EventDetail(row, false, "", false)
	if err != nil {
		return nil, err
	}
	entries, _ := stageTimeline(parent.SubEventDefinitions, int32(value(parent.CapacityMax)))
	return StageRecords(stageItems(entries, slotDate(parent.StartAtISO)))
}
func StageRecords(items []shared.SubEventItem) (bson.A, error) {
	out := make(bson.A, 0, len(items))
	for _, item := range items {
		raw, err := bson.Marshal(item)
		if err != nil {
			return nil, err
		}
		var stage bson.M
		if err = bson.Unmarshal(raw, &stage); err != nil {
			return nil, err
		}
		delete(stage, "runtimeKind")
		delete(stage, "eventId")
		delete(stage, "groupsCount")
		out = append(out, stage)
	}
	return out, nil
}
