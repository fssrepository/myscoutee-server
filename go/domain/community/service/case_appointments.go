package service

import (
	"context"
	"slices"
	"strconv"
	"strings"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"github.com/fssrepository/myscoutee-server/go/domain/community/document"
	"github.com/fssrepository/myscoutee-server/go/domain/community/dto"
	events "github.com/fssrepository/myscoutee-server/go/domain/events/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/events/mapper"
	groups "github.com/fssrepository/myscoutee-server/go/domain/groups/api"
	pricing "github.com/fssrepository/myscoutee-server/go/domain/payments/api"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
)

const calendars = "serviceProviderCalendars"

type appointmentContext struct {
	row                                bson.M
	service                            *dto.ServiceOffering
	calendar                           *document.Calendar
	actor, caseID, serviceID, provider string
	bookable                           bool
}

func providerCalendar(ctx context.Context, db *mongo.Database, provider string) (*document.Calendar, error) {
	c, err := store.One[document.Calendar](db.Collection(calendars).FindOne(ctx, bson.M{"_id": store.MongoID(provider)}))
	if err != nil {
		return nil, err
	}
	if c == nil {
		return &document.Calendar{}, nil
	}
	for i := range c.Appointments {
		a := &c.Appointments[i]
		if a.ID == "" {
			a.ID = a.AlternateID
		}
		a.AlternateID = ""
	}
	return c, nil
}
func appointmentAccess(ctx context.Context, db *mongo.Database, actor, caseID, serviceID, provider string) (*appointmentContext, int) {
	row, status := visibleCase(ctx, db, actor, caseID)
	if status != 200 {
		return nil, status
	}
	s, err := store.One[dto.ServiceOffering](db.Collection(offerings).FindOne(ctx, bson.M{"_id": store.MongoID(serviceID)}))
	if err != nil {
		return nil, 503
	}
	if s == nil {
		return nil, 404
	}
	active, _ := caseConversation(row).Participation(actor)
	if !active || s.BaseGroupID != groups.BaseIDs[1] {
		return nil, 403
	}
	linked, accepted := false, false
	for _, v := range caseDocuments(row, "support") {
		if v["accountId"] == provider && v["serviceId"] == serviceID {
			linked = true
			accepted = accepted || v["status"] == "accepted"
		}
	}
	if !linked {
		return nil, 403
	}
	cal, err := providerCalendar(ctx, db, provider)
	if err != nil {
		return nil, 503
	}
	bookable := accepted && (row["status"] == "open" || row["status"] == "in-progress") && s.Status == "published" && s.SlotsEnabled && slices.Contains(s.StaffAccountIDs, provider)
	return &appointmentContext{row, s, cal, actor, caseID, serviceID, provider, bookable}, 200
}
func (c *appointmentContext) owns(a document.Appointment) bool {
	return a.CustomerAccountID == c.actor && a.CaseID == c.caseID && a.ServiceID == c.serviceID
}
func (c *appointmentContext) bookings() []document.Appointment {
	own := []document.Appointment{}
	for _, a := range c.calendar.Appointments {
		if c.owns(a) && a.Status == "booked" {
			own = append(own, a)
		}
	}
	return own
}

type serviceOccurrence struct {
	id, template string
	start, end   time.Time
}

func (o serviceOccurrence) overlaps(a document.Appointment) bool {
	start, end := util.ParseExactInstant(a.StartAtISO), util.ParseExactInstant(a.EndAtISO)
	return start != nil && end != nil && start.Before(o.end) && end.After(o.start)
}
func (c *appointmentContext) occurrences(from, to time.Time) []serviceOccurrence {
	s := c.service
	if s.StartAtISO == nil || s.EndAtISO == nil {
		return nil
	}
	first, last := util.ParseExactInstant(*s.StartAtISO), util.ParseExactInstant(*s.EndAtISO)
	if first == nil || last == nil {
		return nil
	}
	overrides := map[string]bool{}
	for _, t := range s.SlotTemplates {
		if d := t.OverrideDate; d != nil && len(*d) >= 10 {
			overrides[(*d)[:10]] = true
		}
	}
	var rows []serviceOccurrence
	for _, t := range s.SlotTemplates {
		if t.Closed != nil && *t.Closed || t.ID == nil || t.StartAt == nil {
			continue
		}
		template := util.ParseExactInstant(*t.StartAt)
		if template == nil {
			continue
		}
		freq := s.Frequency
		override := t.OverrideDate != nil && strings.TrimSpace(*t.OverrideDate) != ""
		if override {
			freq = "One-time"
		}
		for _, start := range mapper.SlotOccurrenceStarts(freq, *template, from, to) {
			if !override && overrides[mapper.SlotAnchorDate(start, *template, *first)] {
				continue
			}
			end := start.Add(time.Duration(s.DurationMinutes) * time.Minute)
			if start.Before(*first) || end.After(*last) {
				continue
			}
			rows = append(rows, serviceOccurrence{c.serviceID + ":slot:" + *t.ID + ":" + util.ISO(start), *t.ID, start, end})
		}
	}
	slices.SortFunc(rows, func(a, b serviceOccurrence) int {
		if cmp := a.start.Compare(b.start); cmp != 0 {
			return cmp
		}
		return strings.Compare(a.id, b.id)
	})
	return rows
}
func appointmentRange(start, end *string, now time.Time) (time.Time, time.Time, bool) {
	from := now.UTC().Truncate(24 * time.Hour)
	var err error
	if start != nil {
		from, err = time.Parse(time.DateOnly, *start)
		if err != nil {
			return from, from, false
		}
	}
	to := from.AddDate(0, 0, 31)
	if end != nil {
		to, err = time.Parse(time.DateOnly, *end)
	}
	return from, to.AddDate(0, 0, 1), err == nil && !to.Before(from) && !to.After(from.AddDate(0, 0, 92))
}
func (c *appointmentContext) slot(id, template, start, end string, occupied, available int, mine bool, price pricing.PricingSnapshot) events.CheckoutSlot {
	return events.CheckoutSlot{ID: id, ParentEventID: c.caseID, SlotSourceID: id, SlotTemplateID: template, Title: c.service.Title, Timeframe: start + " – " + end, StartAtISO: start, EndAtISO: end, CapacityTotal: 1, AcceptedMembers: occupied, AvailableSlots: available, BookedByViewer: mine, Amount: price.Amount, Currency: price.Currency, PricingSummaryRows: price.Rows}
}
func (c *appointmentContext) quoteSlot(o serviceOccurrence, now time.Time) events.CheckoutSlot {
	occupied, available, mine := 0, 0, false
	for _, a := range c.calendar.Appointments {
		if a.Status == "booked" && o.overlaps(a) {
			occupied = 1
			mine = mine || c.owns(a) && o.id == a.SlotID
		}
	}
	if occupied == 0 && o.start.After(now) {
		available = 1
	}
	start := util.ISO(o.start)
	quote := pricing.QuoteServiceSlot(c.service.Pricing, o.template, start, occupied, now)
	return c.slot(o.id, o.template, start, util.ISO(o.end), occupied, available, mine, quote)
}
func appointmentDays(rows []events.CheckoutSlot, currency *string) []events.CheckoutSlotDay {
	days := []events.CheckoutSlotDay{}
	index := map[string]int{}
	for _, s := range rows {
		key := s.StartAtISO[:10]
		i, found := index[key]
		if !found {
			i = len(days)
			index[key] = i
			days = append(days, events.CheckoutSlotDay{DateKey: key, LowestAmount: s.Amount, Currency: currency})
		}
		d := &days[i]
		d.SlotCount++
		if s.AvailableSlots > 0 {
			d.AvailableSlots++
		}
		d.BookedByViewer = d.BookedByViewer || s.BookedByViewer
		d.LowestAmount = min(d.LowestAmount, s.Amount)
	}
	return days
}

type AppointmentQuery struct {
	ServiceID, Provider, View, Cursor string
	Start, End                        *string
	Limit                             int
}

func AppointmentSlots(ctx context.Context, db *mongo.Database, actor, caseID string, q AppointmentQuery) (bson.M, int) {
	c, status := appointmentAccess(ctx, db, actor, caseID, q.ServiceID, q.Provider)
	if status != 200 {
		return nil, status
	}
	now := time.Now().UTC()
	from, until, ok := appointmentRange(q.Start, q.End, now)
	if !ok {
		return nil, 400
	}
	offset, _, ok := casePage(q.Cursor, 1)
	if !ok {
		return nil, 400
	}
	own := c.bookings()
	rows := []events.CheckoutSlot{}
	if q.View == "basket" || !c.bookable {
		for _, a := range own {
			if start := util.ParseExactInstant(a.StartAtISO); start != nil && start.After(now) {
				rows = append(rows, c.slot(a.SlotID, a.SlotTemplateID, a.StartAtISO, a.EndAtISO, 1, 0, true, pricing.PricingSnapshot{Amount: a.Amount, Currency: a.Currency, Rows: a.PricingSummaryRows}))
			}
		}
	} else {
		for _, o := range c.occurrences(from, until.Add(-time.Second)) {
			rows = append(rows, c.quoteSlot(o, now))
		}
	}
	usd := "USD"
	currency := &usd
	if cfg := c.service.Pricing; cfg != nil {
		currency = cfg.Currency
	}
	begin := min(offset, len(rows))
	end := min(begin+max(1, min(100, q.Limit)), len(rows))
	var next any
	if end < len(rows) {
		next = strconv.Itoa(end)
	}
	result := bson.M{"eventId": caseID, "mode": "service", "days": appointmentDays(rows, currency), "slots": rows[begin:end], "total": len(rows), "nextCursor": next, "currency": currency, "optionalSubEvents": []any{}, "checkoutBasket": nil}
	return bson.M{"result": result, "version": c.calendar.Version, "appointments": own, "service": c.service}, 200
}
