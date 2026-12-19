package mapper

import (
	"cmp"
	"slices"
	"strconv"
	"strings"
	"time"

	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-server/go/domain/assets/dto"
	"go.mongodb.org/mongo-driver/v2/bson"
)

func text(row bson.M, key string) string { s, _ := row[key].(string); return strings.TrimSpace(s) }
func optional(value string) *string {
	if value == "" {
		return nil
	}
	return &value
}

func dateOnly(value string) time.Time {
	s := strings.TrimSpace(value)
	if len(s) < 10 {
		return time.Time{}
	}
	day, _ := time.Parse(time.DateOnly, s[:10])
	return day
}
func dateTime(s string) time.Time {
	s = strings.TrimSpace(s)
	if t := util.ParseExactInstant(s); t != nil {
		return *t
	}
	for _, layout := range []string{"2006-01-02T15:04:05", "2006-01-02T15:04"} {
		if t, err := time.Parse(layout, strings.ReplaceAll(s, "/", "-")); err == nil {
			return t
		}
	}
	return dateOnly(s)
}
func calendarDay(s string) time.Time {
	if d := dateOnly(s); !d.IsZero() {
		return d
	}
	return dateTime(s).Truncate(24 * time.Hour)
}

type dateRange struct{ start, end time.Time }

func (r dateRange) overlaps(other dateRange) bool {
	return !r.start.IsZero() && !other.start.IsZero() && r.start.Before(other.end) && other.start.Before(r.end)
}
func queryRange(q dto.AssetAvailabilityQuery) dateRange {
	start, end := calendarDay(q.RangeStart), calendarDay(q.RangeEnd)
	if start.IsZero() {
		start = end
	}
	if start.IsZero() {
		start = dateOnly(q.DateISO)
		return dateRange{start, start.AddDate(0, 0, 1)}
	}
	// A date-only rangeEnd includes that day. A timestamp marks the exclusive boundary.
	if !end.IsZero() && len(strings.TrimSpace(q.RangeEnd)) == 10 {
		end = end.AddDate(0, 0, 1)
	}
	if end.IsZero() || end.Equal(start) {
		end = start.AddDate(0, 0, 1)
	}
	if end.Before(start) {
		start, end = end, start
	}
	return dateRange{start, end}
}

type request struct {
	source, booking    bson.M
	id, window         string
	days               dateRange
	start, end         time.Time
	manual, pending    bool
	quantity, capacity int
}

func readRequest(row bson.M) request {
	b, _ := row["booking"].(bson.M)
	id := text(row, "_id")
	if v, ok := row["_id"].(bson.ObjectID); ok {
		id = v.Hex()
	}
	manual := text(row, "requestKind") == "manual"
	r := request{source: row, booking: b, id: id, manual: manual, pending: !manual && text(row, "status") != "accepted", quantity: max(1, accounts.Count(b["quantity"])), capacity: max(0, accounts.Count(row["assetCapacity"]))}
	s := cmp.Or(text(b, "startAtIso"), text(row, "requestedAtIso"))
	e := text(b, "endAtIso")
	r.start = dateTime(s)
	if !r.start.IsZero() {
		r.end = dateTime(e)
		if !r.end.After(r.start) {
			r.end = r.start.AddDate(0, 0, 1)
		}
	}
	if b != nil {
		r.days = dateRange{calendarDay(s), calendarDay(e)}
		if !r.days.end.After(r.days.start) {
			r.days.end = r.days.start.AddDate(0, 0, 1)
		}
		r.window = strings.Join(util.TrimmedStrings([]string{text(b, "eventId"), text(b, "subEventId"), text(b, "slotLabel"), text(b, "timeframe")}), "|")
	}
	return r
}

func (r request) matches(filter, order string, now time.Time) bool {
	if order != "all" && (r.end.IsZero() || r.end.Before(now) != (order == "earlier")) {
		return false
	}
	switch filter {
	case "active-items":
		return !r.pending
	case "borrowed-items":
		return !r.pending && !r.manual
	case "pending-requests":
		return r.pending
	}
	return true
}
func (r request) overlaps(other request) bool {
	if r.id == other.id {
		return true
	}
	if r.days.start.IsZero() || other.days.start.IsZero() {
		return r.window != "" && r.window == other.window
	}
	return r.days.overlaps(other.days)
}
func (r request) bucket() int {
	if r.pending {
		return 0
	}
	if r.manual {
		return 2
	}
	return 1
}
func (r request) day() time.Time {
	if r.days.start.IsZero() {
		return calendarDay(text(r.source, "requestedAtIso"))
	}
	return r.days.start
}

type counts struct{ occupied, pending, quantity, items int }

func (c *counts) add(r request) {
	c.items++
	switch {
	case r.pending:
		c.pending++
		c.quantity += r.quantity
	case r.manual:
		c.occupied++
	default:
		c.occupied += r.quantity
	}
}

func scheduleLabel(b bson.M) *string {
	start, end := dateTime(text(b, "startAtIso")), dateTime(text(b, "endAtIso"))
	if start.IsZero() || end.IsZero() {
		return optional(cmp.Or(text(b, "timeframe"), text(b, "slotLabel")))
	}
	layout := "Jan 2 3:04 PM"
	if start.Truncate(24*time.Hour) == end.Truncate(24*time.Hour) {
		layout = "3:04 PM"
	}
	return optional(start.Format("Jan 2 3:04 PM") + " - " + end.Format(layout))
}
func (r request) menu() []string {
	scoped := text(r.booking, "eventId") != "" && text(r.booking, "subEventId") != ""
	switch {
	case r.pending:
		return []string{"accept", "remove"}
	case r.manual && scoped:
		return []string{"manage"}
	case !r.manual && !(scoped && strings.EqualFold(text(r.source, "requestKind"), "borrow")):
		return []string{"makeManager"}
	default:
		return []string{}
	}
}
func (r request) row(c counts) dto.AssetOccupancyRow {
	src, b := r.source, r.booking
	asset := text(src, "assetId")
	id := cmp.Or(text(src, "requestId"), strings.TrimSpace(strings.TrimPrefix(r.id, asset+":request:")))
	note := text(src, "note")
	switch note {
	case "Awaiting owner confirmation.", "Approved and synced with the plan.", "Reserved and assigned by the owner.", "Borrow request approved by the owner.", "Promoted to asset manager.":
		note = ""
	}
	date := ""
	if !r.days.start.IsZero() {
		date = r.days.start.Format(time.DateOnly)
	}
	status, kind, gender := "accepted", "borrow", "woman"
	remaining := r.capacity - c.occupied
	if r.manual {
		status, kind = "assigned", "manual"
	} else if r.pending {
		status = "pending"
		remaining -= r.quantity
	}
	if text(src, "gender") == "man" {
		gender = "man"
	}
	start, end := optional(text(b, "startAtIso")), optional(text(b, "endAtIso"))
	event, sub := text(b, "eventTitle"), text(b, "subEventTitle")
	return dto.AssetOccupancyRow{
		ID: id, AssetID: asset, OwnerUserID: text(src, "ownerUserId"), UserID: text(src, "userId"),
		DateISO: date, StartAtISO: start, EndAtISO: end, Title: text(src, "name"),
		Subtitle: optional(strings.Join(util.TrimmedStrings([]string{event, sub}), " · ")), Detail: optional(note),
		ScheduleLabel: scheduleLabel(b), AvatarInitials: optional(text(src, "initials")), Gender: gender, Status: status, RequestKind: kind,
		Quantity: r.quantity, Occupied: c.occupied, Capacity: r.capacity, Remaining: remaining, PendingCount: c.pending, PendingQuantity: c.quantity,
		EventID: optional(text(b, "eventId")), EventTitle: optional(event), SubEventID: optional(text(b, "subEventId")), SubEventTitle: optional(sub),
		SubEventStartAtISO: start, SubEventEndAtISO: end, MenuActions: r.menu(),
	}
}

func bounds(q dto.AssetAvailabilityQuery, total, size int) (int, int, *string) {
	if q.PageSize != nil {
		size = min(120, max(1, *q.PageSize))
	}
	start := 0
	if cursor, err := strconv.ParseInt(strings.TrimSpace(q.Cursor), 10, 32); err == nil && cursor >= 0 {
		start = int(cursor)
	} else if q.Page != nil {
		start = max(0, *q.Page) * size
	}
	start = min(start, total)
	end := min(start+size, total)
	if end < total {
		return start, end, new(strconv.Itoa(end))
	}
	return start, end, nil
}

func OccupancyPage(rows []bson.M, q dto.AssetAvailabilityQuery, now time.Time) dto.AssetOccupancyPage[dto.AssetOccupancyRow] {
	order, filter := strings.TrimSpace(q.Order), strings.TrimSpace(q.Filter)
	if order != "earlier" {
		order = "later"
	}
	scope := queryRange(q)
	source := make([]request, len(rows))
	selected := []int{}
	for i, row := range rows {
		r := readRequest(row)
		source[i] = r
		if r.matches(filter, order, now) && (scope.start.IsZero() || scope.overlaps(r.days)) {
			selected = append(selected, i)
		}
	}
	direction := 1
	if order == "earlier" {
		direction = -1
	}
	slices.SortStableFunc(selected, func(i, j int) int {
		a, b := source[i], source[j]
		return cmp.Or(direction*a.day().Compare(b.day()), direction*cmp.Compare(a.start.UnixMilli(), b.start.UnixMilli()), cmp.Compare(a.bucket(), b.bucket()), strings.Compare(a.id, b.id))
	})
	from, to, next := bounds(q, len(selected), 20)
	items := make([]dto.AssetOccupancyRow, 0, to-from)
	// Filters select visible rows. Capacity still reflects all overlapping requests.
	var totals counts
	if !scope.start.IsZero() {
		for _, other := range source {
			if scope.overlaps(other.days) {
				totals.add(other)
			}
		}
	}
	for _, i := range selected[from:to] {
		r := source[i]
		c := totals
		if scope.start.IsZero() {
			for _, other := range source {
				if r.overlaps(other) {
					c.add(other)
				}
			}
		}
		items = append(items, r.row(c))
	}
	return dto.AssetOccupancyPage[dto.AssetOccupancyRow]{Items: items, Total: len(selected), NextCursor: next}
}

func OccupancyStatsPage(owner, asset string, rows []bson.M, q dto.AssetAvailabilityQuery, now time.Time) dto.AssetOccupancyPage[dto.AssetOccupancyStat] {
	order, filter := strings.TrimSpace(q.Order), strings.TrimSpace(q.Filter)
	if order != "earlier" && order != "later" {
		order = "all"
	}
	start, end := dateOnly(q.RangeStart), dateOnly(q.RangeEnd)
	if start.IsZero() {
		start = time.Date(now.UTC().Year(), now.UTC().Month(), 1, 0, 0, 0, 0, time.UTC)
	}
	if end.IsZero() {
		end = time.Date(start.Year(), start.Month()+1, 0, 0, 0, 0, 0, time.UTC)
	}
	if end.Before(start) {
		start, end = end, start
	}
	total := int((end.Unix()-start.Unix())/86400) + 1
	from, to, next := bounds(q, total, 60)
	source := []request{}
	capacity := 0
	for _, row := range rows {
		r := readRequest(row)
		if r.matches(filter, order, now) {
			source = append(source, r)
			if capacity == 0 {
				capacity = r.capacity
			}
		}
	}
	items := make([]dto.AssetOccupancyStat, 0, to-from)
	for i := from; i < to; i++ {
		day := start.AddDate(0, 0, i)
		if order == "earlier" {
			day = end.AddDate(0, 0, -i)
		}
		span := dateRange{day, day.AddDate(0, 0, 1)}
		var c counts
		for _, r := range source {
			if span.overlaps(r.days) {
				c.add(r)
			}
		}
		date := day.Format(time.DateOnly)
		items = append(items, dto.AssetOccupancyStat{ID: asset + ":" + date, AssetID: asset, OwnerUserID: owner, DateISO: date, StartAtISO: date + "T00:00", EndAtISO: span.end.Format(time.DateOnly) + "T00:00", Occupied: c.occupied, Capacity: capacity, PendingCount: c.pending, PendingQuantity: c.quantity, ItemCount: c.items})
	}
	return dto.AssetOccupancyPage[dto.AssetOccupancyStat]{Items: items, Total: total, NextCursor: next}
}
