package service

import (
	"cmp"
	"context"
	"slices"
	"strconv"
	"strings"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	shared "github.com/fssrepository/myscoutee-server/go/common/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/events/dto"
	price "github.com/fssrepository/myscoutee-server/go/domain/payments/api"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

func definitionScore(row bson.M, uid string) int {
	length := func(key string) int { a, _ := row[key].(bson.A); return len(a) }
	score := length("slotTemplates")*100 + length("subEventDefinitions")*40 + length("subEvents")*10
	if GeneratedSlot(row) {
		score -= 10000
	}
	if memberText(row, "ownerUserId") == uid {
		score += 2000
	}
	if memberText(row, "creatorUserId") == uid {
		score += 1000
	}
	if slices.Contains(accounts.ProfileStrings(row["admins"]), uid) {
		score += 400
	}
	if row["subEventsEnabled"] == false {
		score -= 500
	} else {
		score += 100
	}
	if row["slotsEnabled"] == true {
		score += 500
	}
	if StoredStatus(row) == "A" {
		score += 5
	}
	return score
}

func preferredDefinition(ctx context.Context, db *mongo.Database, id, uid string, checkout bool) (bson.M, error) {
	projection := bson.M{
		"sourceId": 1, "workspaceGroupId": 1, "ownerUserId": 1, "creatorUserId": 1, "admins": 1, "status": 1, "generated": 1, "eventType": 1, "parentEventId": 1,
		"subEventsEnabled": 1, "slotsEnabled": 1, "slotTemplates": 1, "subEventDefinitions": 1, "subEvents.id": 1, "upcomingSlots": 1,
		"mode": 1, "title": 1, "timeframe": 1, "startAtIso": 1, "endAtIso": 1, "pricing": 1}
	if !checkout {
		delete(projection, "subEvents.id")
		delete(projection, "upcomingSlots")
		for _, key := range []string{"subEvents", "capacityMin", "capacityMax", "subtitle", "location", "frequency", "mingleConfiguration", "slotTemplateId", "acceptedMembers", "pendingMembers"} {
			projection[key] = 1
		}
	}
	rows, err := store.Find[bson.M](ctx, db.Collection("events"), bson.M{"sourceId": id}, options.Find().SetProjection(projection))
	if err != nil {
		return nil, err
	}
	var best bson.M
	bestScore := 0
	for _, row := range rows {
		if score := definitionScore(row, uid); best == nil || score > bestScore {
			best, bestScore = row, score
		}
	}
	return best, nil
}

func CheckoutParent(ctx context.Context, db *mongo.Database, user bson.M, id string) (bson.M, string, error) {
	return definitionParent(ctx, db, user, id, true)
}
func definitionParent(ctx context.Context, db *mongo.Database, user bson.M, id string, checkout bool) (bson.M, string, error) {
	id = strings.TrimSpace(id)
	uid, workspace := memberText(user, "userId"), memberText(user, "workspaceGroupId")
	if id == "" || uid == "" {
		return nil, "", nil
	}
	selected, err := preferredDefinition(ctx, db, id, uid, checkout)
	if err != nil || selected == nil || memberText(selected, "workspaceGroupId") != workspace {
		return nil, "", err
	}
	if GeneratedSlot(selected) {
		id = cmp.Or(memberText(selected, "parentEventId"), id)
	}
	if checkout {
		if err = refreshEventSlots(ctx, db, id); err != nil {
			return nil, "", err
		}
	} else if id == memberText(selected, "sourceId") {
		return selected, id, nil
	}
	parent, err := preferredDefinition(ctx, db, id, uid, checkout)
	if parent == nil {
		parent = selected
	}
	if err != nil || memberText(parent, "workspaceGroupId") != workspace {
		return nil, "", err
	}
	return parent, id, nil
}

func checkoutDate(value string) time.Time {
	value = strings.TrimSpace(value)
	if len(value) > 10 {
		value = value[:10]
	}
	d, _ := time.Parse(time.DateOnly, value)
	return d
}
func checkoutOccurrences(parent bson.M, q dto.CheckoutSlotsQuery, past, basket bool, now time.Time) []bson.M {
	from := checkoutDate(util.FirstNonBlank(q.RangeStart, q.AnchorDate))
	to := checkoutDate(q.RangeEnd)
	if !past && strings.EqualFold(strings.TrimSpace(q.View), "day") && from.Equal(to) {
		to = time.Time{}
	}
	raw, _ := parent["upcomingSlots"].(bson.A)
	slots := make([]bson.M, 0, len(raw))
	for _, v := range raw {
		slot, _ := v.(bson.M)
		start, end := util.SortableDate(memberText(slot, "startAtIso")), util.SortableDate(memberText(slot, "endAtIso"))
		if end <= 0 {
			end = start
		}
		if end <= 0 || (end <= now.UnixMilli()) != past {
			continue
		}
		if !basket && (!from.IsZero() && end < from.UnixMilli() || !to.IsZero() && start >= to.AddDate(0, 0, 1).UnixMilli()) {
			continue
		}
		slots = append(slots, slot)
	}
	return slots
}
func bookedSlots(ctx context.Context, db *mongo.Database, uid string, slots []bson.M) (map[string]bool, error) {
	ids := make([]string, 0, len(slots))
	for _, slot := range slots {
		if id := memberText(slot, "id"); id != "" {
			ids = append(ids, id)
		}
	}
	if len(ids) == 0 {
		return nil, nil
	}
	members, err := store.Find[bson.M](ctx, db.Collection("activityMembers"), bson.M{"ownerType": "event", "ownerId": bson.M{"$in": ids}, "userId": uid, "status": "accepted"}, options.Find().SetProjection(bson.M{"_id": 0, "ownerId": 1}))
	if err != nil {
		return nil, err
	}
	booked := map[string]bool{}
	for _, row := range members {
		booked[memberText(row, "ownerId")] = true
	}
	return booked, nil
}
func checkoutString(row bson.M, key string) *string {
	if v, ok := row[key].(string); ok {
		return &v
	}
	return nil
}
func checkoutSlot(row bson.M, cfg *shared.PricingConfig, reserved int, booked bool, now time.Time) dto.CheckoutSlot {
	id, template, start := memberText(row, "id"), memberText(row, "slotTemplateId"), memberText(row, "startAtIso")
	total, accepted, pending := max(0, accounts.Count(row["capacityTotal"])), max(0, accounts.Count(row["acceptedMembers"])), max(0, accounts.Count(row["pendingMembers"]))
	quote := price.PreviewSlotPricing(cfg, price.SlotPricing{Template: template, StartsAt: start, Capacity: total, Accepted: accepted}, now)
	return dto.CheckoutSlot{ID: id, SlotSourceID: id, ParentEventID: memberText(row, "parentEventId"), SlotTemplateID: template, Title: checkoutString(row, "title"), Timeframe: memberText(row, "timeframe"), StartAtISO: start, EndAtISO: memberText(row, "endAtIso"),
		CapacityTotal: total, AcceptedMembers: accepted, PendingMembers: pending, AvailableSlots: max(0, total-accepted-pending-reserved), BookedByViewer: booked, Amount: quote.Amount, Currency: quote.Currency, PricingSummaryRows: quote.Rows}
}
func checkoutDays(slots []dto.CheckoutSlot) []dto.CheckoutSlotDay {
	days := []dto.CheckoutSlotDay{}
	index := map[string]int{}
	for _, slot := range slots {
		ms := util.SortableDate(slot.StartAtISO)
		if ms <= 0 {
			continue
		}
		key := time.UnixMilli(ms).UTC().Format(time.DateOnly)
		i, ok := index[key]
		if !ok {
			i = len(days)
			index[key] = i
			days = append(days, dto.CheckoutSlotDay{DateKey: key})
		}
		d := &days[i]
		d.SlotCount++
		d.BookedByViewer = d.BookedByViewer || slot.BookedByViewer
		if slot.AvailableSlots > 0 && (d.AvailableSlots == 0 || slot.Amount < d.LowestAmount) {
			d.LowestAmount = max(0, slot.Amount)
		}
		d.AvailableSlots += slot.AvailableSlots
		d.Currency = &slot.Currency
	}
	return days
}
func basketSlots(parent bson.M, basket *dto.CheckoutBasket, slots []dto.CheckoutSlot, currency string) []dto.CheckoutSlot {
	rows := []dto.CheckoutSlot{}
	if basket == nil {
		return rows
	}
	current := map[string]dto.CheckoutSlot{}
	for _, slot := range slots {
		current[slot.ID] = slot
	}
	for _, item := range basket.Items {
		id := item.SlotSourceID
		if item.Kind != "event" || id == "" {
			continue
		}
		paid := item.ResultState == "succeeded"
		if slot, ok := current[id]; !paid && ok {
			rows = append(rows, slot)
			continue
		}
		start, end := memberText(parent, "startAtIso"), memberText(parent, "endAtIso")
		if date := item.SelectedDateKey; date != "" {
			start, end = date+"T00:00:00.000Z", date+"T23:59:59.000Z"
		}
		qty := max(1, item.Quantity)
		rows = append(rows, dto.CheckoutSlot{ID: id, SlotSourceID: id, ParentEventID: memberText(parent, "sourceId"), SlotTemplateID: item.SlotTemplateID,
			Title: checkoutString(parent, "title"), Timeframe: util.FirstNonBlank(item.Detail, memberText(parent, "timeframe"), "Selected slot"), StartAtISO: start, EndAtISO: end,
			CapacityTotal: qty, AvailableSlots: qty, BookedByViewer: paid, Amount: max(0, item.Amount), Currency: cmp.Or(item.Currency, currency), PricingSummaryRows: item.PricingSummaryRows})
	}
	return rows
}

func checkoutCurrency(cfg *shared.PricingConfig, fallback string) string {
	if cfg != nil && cfg.Currency != nil {
		return util.FirstNonBlank(strings.ToUpper(*cfg.Currency), fallback)
	}
	return fallback
}
func optionalEvents(parent bson.M, reservations map[string]int, fallback string) ([]dto.CheckoutOptionalSubEvent, error) {
	items := []dto.CheckoutOptionalSubEvent{}
	if parent["subEventsEnabled"] != true {
		return items, nil
	}
	sources := []bson.M{parent}
	templates, _ := parent["slotTemplates"].(bson.A)
	for _, v := range templates {
		if t, ok := v.(bson.M); ok {
			sources = append(sources, t)
		}
	}
	seen := map[string]bool{}
	for _, src := range sources {
		definitions, _ := src["subEventDefinitions"].(bson.A)
		for i, v := range definitions {
			d, ok := v.(bson.M)
			if !ok {
				continue
			}
			id := memberText(d, "id")
			key := cmp.Or(id, "subevent-"+strconv.Itoa(i+1))
			if seen[key] {
				continue
			}
			seen[key] = true
			if d["optional"] != true {
				continue
			}
			cfg, err := price.ReadPricing(d)
			if err != nil {
				return nil, err
			}
			capacity, reserved := max(0, accounts.Count(d["capacityMax"])), reservations[id]
			name := memberText(d, "name")
			item := dto.CheckoutOptionalSubEvent{ID: cmp.Or(id, "optional"), Name: cmp.Or(name, id, "Optional sub event"), Description: checkoutString(d, "description"),
				CapacityTotal: capacity, ReservedCount: reserved, AvailableCount: max(0, capacity-reserved), Currency: checkoutCurrency(cfg, fallback), PricingSummaryRows: []dto.PricingSummaryRow{}}
			if cfg != nil && (cfg.Enabled == nil || *cfg.Enabled) {
				if cfg.BasePrice != nil {
					item.Amount = price.RoundMoney(max(0, *cfg.BasePrice))
				}
				item.PricingSummaryRows = append(item.PricingSummaryRows, dto.PricingSummaryRow{Key: "subevent:" + item.ID + ":base", Label: cmp.Or(name, "Optional sub event"), Amount: new(item.Amount), Currency: item.Currency, Multiplier: 1})
			}
			items = append(items, item)
		}
	}
	return items, nil
}

func CheckoutSlots(ctx context.Context, db *mongo.Database, parent bson.M, eventID, uid string, q dto.CheckoutSlotsQuery, basket *dto.CheckoutBasket, reservations dto.CheckoutReservations) (*dto.CheckoutSlotsResult, error) {
	past, basketView := strings.EqualFold(strings.TrimSpace(q.Order), "past"), strings.EqualFold(strings.TrimSpace(q.View), "basket")
	now := time.Now()
	occurrences := checkoutOccurrences(parent, q, past, basketView, now)
	booked, err := bookedSlots(ctx, db, uid, occurrences)
	if err != nil {
		return nil, err
	}
	cfg, err := price.ReadPricing(parent)
	if err != nil {
		return nil, err
	}
	currency := checkoutCurrency(cfg, "USD")
	slots := make([]dto.CheckoutSlot, 0, len(occurrences))
	for _, slot := range occurrences {
		id := memberText(slot, "id")
		slots = append(slots, checkoutSlot(slot, cfg, reservations.Slots[id], booked[id], now))
	}
	order := func(a, b dto.CheckoutSlot) int {
		direction := cmp.Compare(util.SortableDate(a.StartAtISO), util.SortableDate(b.StartAtISO))
		if past {
			return -direction
		}
		return direction
	}
	slices.SortStableFunc(slots, order)
	days := checkoutDays(slots)
	if basketView {
		slots = basketSlots(parent, basket, slots, currency)
		slices.SortStableFunc(slots, order)
	}
	if len(slots) > 0 {
		currency = slots[0].Currency
	}
	optional, err := optionalEvents(parent, reservations.Optional, currency)
	if err != nil {
		return nil, err
	}
	offset, err := strconv.ParseInt(strings.TrimSpace(q.Cursor), 10, 32)
	if err != nil {
		offset = 0
	}
	limit := 15
	if q.Limit != nil {
		limit = max(1, min(60, *q.Limit))
	}
	from := min(len(slots), max(0, int(offset)))
	to := min(len(slots), from+limit)
	result := &dto.CheckoutSlotsResult{EventID: eventID, Mode: checkoutString(parent, "mode"), Days: days, Slots: slots[from:to], Total: len(slots), Currency: currency, OptionalSubEvents: optional, CheckoutBasket: basket}
	if to < len(slots) {
		result.NextCursor = new(strconv.Itoa(to))
	}
	return result, nil
}
