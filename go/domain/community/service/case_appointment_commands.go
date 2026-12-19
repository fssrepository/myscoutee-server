package service

import (
	"context"
	"regexp"
	"slices"
	"strings"
	"time"
	"unicode/utf16"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"github.com/fssrepository/myscoutee-server/go/domain/community/document"
	pricing "github.com/fssrepository/myscoutee-server/go/domain/payments/api"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
)

type AppointmentSelection struct {
	ServiceID         string
	ProviderAccountID string
	SlotIDs           []*string
	Version           *int64
	OperationID       string
}

func persistCalendar(ctx context.Context, db *mongo.Database, provider string, cal *document.Calendar) int {
	old := cal.Version
	next := int64(0)
	if old != nil {
		next = *old + 1
	}
	cal.Version = &next
	record := struct {
		ID       store.MongoID      `bson:"_id"`
		Calendar *document.Calendar `bson:",inline"`
	}{store.MongoID(provider), cal}
	col := db.Collection(calendars)
	if old == nil {
		_, err := col.InsertOne(ctx, record)
		if mongo.IsDuplicateKeyError(err) {
			return 409
		}
		if err != nil {
			return 503
		}
	} else {
		res, err := col.ReplaceOne(ctx, bson.M{"_id": record.ID, "version": *old}, record)
		if err != nil {
			return 503
		}
		if res.MatchedCount != 1 {
			return 409
		}
	}
	return 200
}
func appointmentChange(row bson.M, key string) (*CaseChange, int) {
	change := &CaseChange{Record: row, Action: "appointments-updated", OccurrenceKey: key}
	raw, err := bson.Marshal(row)
	if err != nil || bson.Unmarshal(raw, &change.Conversation) != nil {
		return nil, 503
	}
	return change, 200
}
func CancelAppointment(ctx context.Context, db *mongo.Database, actor, caseID, provider, id string) (*CaseChange, int) {
	row, status := visibleCase(ctx, db, actor, caseID)
	if status != 200 {
		return nil, status
	}
	cal, err := providerCalendar(ctx, db, provider)
	if err != nil {
		return nil, 503
	}
	for i := range cal.Appointments {
		a := &cal.Appointments[i]
		if a.ID != id || a.CaseID != caseID {
			continue
		}
		if actor != provider && actor != a.CustomerAccountID && row["ownerAccountId"] != actor {
			return nil, 403
		}
		if a.Status != "cancelled" {
			a.Status = "cancelled"
			a.UpdatedAtISO = util.ISO(time.Now().UTC())
			cal.Operation, cal.Signature = nil, nil
			if status := persistCalendar(ctx, db, provider, cal); status != 200 {
				return nil, status
			}
		}
		return appointmentChange(row, "cancel:"+id)
	}
	return nil, 404
}

var slotTimestamp = regexp.MustCompile(`:([0-9]{4}-[0-9]{2}-[0-9]{2}T.*Z)$`)

func (c *appointmentContext) newAppointment(id string, now time.Time) (document.Appointment, int) {
	var empty document.Appointment
	if !c.bookable {
		return empty, 409
	}
	if !strings.HasPrefix(id, c.serviceID+":slot:") {
		return empty, 400
	}
	match := slotTimestamp.FindStringSubmatch(id)
	if match == nil {
		return empty, 400
	}
	at := util.ParseExactInstant(match[1])
	if at == nil {
		return empty, 400
	}
	// Only the stored schedule can authorize the requested slot.
	day := at.Truncate(24 * time.Hour)
	for _, o := range c.occurrences(day, day.Add(24*time.Hour-time.Second)) {
		if o.id != id {
			continue
		}
		if !o.start.After(now) {
			return empty, 409
		}
		for _, a := range c.calendar.Appointments {
			if a.Status == "booked" && !c.owns(a) && o.overlaps(a) {
				return empty, 409
			}
		}
		start := util.ISO(o.start)
		quote := pricing.QuoteServiceSlot(c.service.Pricing, o.template, start, 0, now)
		return document.Appointment{ID: util.UUID(), CaseID: c.caseID, ServiceID: c.serviceID, ProviderAccountID: c.provider, CustomerAccountID: c.actor, SlotID: id, SlotTemplateID: o.template, StartAtISO: start, EndAtISO: util.ISO(o.end), Status: "booked", Amount: quote.Amount, Currency: quote.Currency, PricingSummaryRows: quote.Rows, CreatedAtISO: util.ISO(now), UpdatedAtISO: util.ISO(now)}, 200
	}
	return empty, 409
}
func (c *appointmentContext) selectSlots(ids []string, now time.Time) int {
	previous := map[string]document.Appointment{}
	cal := c.calendar
	for i := range cal.Appointments {
		a := &cal.Appointments[i]
		if !c.owns(*a) || a.Status != "booked" {
			continue
		}
		start := util.ParseExactInstant(a.StartAtISO)
		if start == nil || !start.After(now) {
			continue
		}
		if slices.Contains(ids, a.SlotID) {
			previous[a.SlotID] = *a
		} else {
			a.Status = "cancelled"
			a.UpdatedAtISO = util.ISO(now)
		}
	}
	selected := make([]document.Appointment, 0, len(ids))
	if cal.Appointments == nil {
		cal.Appointments = []document.Appointment{}
	}
	for _, id := range ids {
		a, found := previous[id]
		if !found {
			var status int
			a, status = c.newAppointment(id, now)
			if status != 200 {
				return status
			}
			cal.Appointments = append(cal.Appointments, a)
		}
		start, end := util.ParseExactInstant(a.StartAtISO), util.ParseExactInstant(a.EndAtISO)
		if start == nil || end == nil {
			return 503
		}
		o := serviceOccurrence{start: *start, end: *end}
		if slices.ContainsFunc(selected, o.overlaps) {
			return 409
		}
		selected = append(selected, a)
	}
	return 200
}
func SaveAppointments(ctx context.Context, db *mongo.Database, actor, caseID string, q AppointmentSelection) (bson.M, *CaseChange, int) {
	if strings.TrimSpace(q.OperationID) == "" || util.Length(q.OperationID) > 100 || q.SlotIDs == nil || len(q.SlotIDs) > 50 {
		return nil, nil, 400
	}
	ids := make([]string, len(q.SlotIDs))
	for i, v := range q.SlotIDs {
		if v == nil {
			return nil, nil, 400
		}
		ids[i] = *v
	}
	c, status := appointmentAccess(ctx, db, actor, caseID, q.ServiceID, q.ProviderAccountID)
	if status != 200 {
		return nil, nil, status
	}
	if c.row["ownerAccountId"] != actor && !slices.Contains(caseConversation(c.row).Audience, actor) {
		return nil, nil, 403
	}
	slices.SortFunc(ids, func(a, b string) int { return slices.Compare(utf16.Encode([]rune(a)), utf16.Encode([]rune(b))) })
	ids = slices.Compact(ids)
	signature := actor + ":" + caseID + ":" + q.ServiceID + ":" + strings.Join(ids, "|")
	cal := c.calendar
	if cal.Operation != nil && *cal.Operation == q.OperationID {
		if cal.Signature == nil || *cal.Signature != signature {
			return nil, nil, 409
		}
	} else {
		if (cal.Version == nil) != (q.Version == nil) || cal.Version != nil && *cal.Version != *q.Version {
			return nil, nil, 409
		}
		if status := c.selectSlots(ids, time.Now().UTC()); status != 200 {
			return nil, nil, status
		}
		cal.Operation, cal.Signature = &q.OperationID, &signature
		if status := persistCalendar(ctx, db, c.provider, cal); status != 200 {
			return nil, nil, status
		}
	}
	change, status := appointmentChange(c.row, q.OperationID)
	return bson.M{"version": cal.Version, "appointments": c.bookings()}, change, status
}
