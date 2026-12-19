package service

import (
	"cmp"
	"context"
	shared "github.com/fssrepository/myscoutee-server/go/common/dto"
	price "github.com/fssrepository/myscoutee-server/go/domain/payments/api"
	"strings"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-server/go/domain/events/dto"
	events "github.com/fssrepository/myscoutee-server/go/domain/events/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

func checkoutEvents(ctx context.Context, db *mongo.Database, id string) ([]bson.M, error) {
	return store.Find[bson.M](ctx, db.Collection("events"), bson.M{"sourceId": id}, options.Find().SetProjection(bson.M{
		"sourceId": 1, "workspaceGroupId": 1, "parentEventId": 1, "ownerUserId": 1, "creatorUserId": 1, "generated": 1, "eventType": 1, "status": 1,
		"cancelledAtIso": 1, "slotTemplates": 1, "subEventDefinitions": 1, "pricing": 1, "upcomingSlots": 1, "paymentDeadlineEnabled": 1, "paymentDeadlineHours": 1, "startAtIso": 1, "endAtIso": 1,
		"slotTemplateId": 1, "title": 1, "timeframe": 1, "capacityTotal": 1, "pendingMembers": 1, "acceptedMembers": 1,
	}))
}

func checkoutParent(ctx context.Context, db *mongo.Database, id string) (bson.M, int) {
	for depth := 0; depth < 2; depth++ {
		rows, err := checkoutEvents(ctx, db, id)
		if err != nil {
			return nil, 503
		}
		if len(rows) == 0 {
			return nil, 404
		}
		var selected bson.M
		best := -1
		for _, row := range rows {
			if events.GeneratedSlot(row) {
				continue
			}
			score := 0
			if row["pricing"] != nil {
				score += 4
			}
			if owner := text(row, "ownerUserId"); owner != "" && owner == text(row, "creatorUserId") {
				score += 2
			}
			if events.StoredStatus(row) == "A" {
				score++
			}
			if score > best {
				selected, best = row, score
			}
		}
		if selected != nil {
			return selected, 200
		}
		if depth == 0 {
			id = text(rows[0], "parentEventId")
			if id == "" {
				return rows[0], 200
			}
		}
	}
	return nil, 404
}

func checkoutSlot(ctx context.Context, db *mongo.Database, parent bson.M, id string) (bson.M, int) {
	if id == "" {
		return nil, 200
	}
	slots, _ := parent["upcomingSlots"].(bson.A)
	for _, v := range slots {
		slot, _ := v.(bson.M)
		if text(slot, "id") == id {
			return slot, 200
		}
	}
	rows, err := checkoutEvents(ctx, db, id)
	if err != nil {
		return nil, 503
	}
	for _, row := range rows {
		if !events.GeneratedSlot(row) {
			continue
		}
		if text(row, "parentEventId") != text(parent, "sourceId") {
			return nil, 422
		}
		row["id"] = id
		for _, k := range []string{"title", "timeframe", "startAtIso", "endAtIso"} {
			row[k] = cmp.Or(text(row, k), text(parent, k))
		}
		return row, 200
	}
	return nil, 422
}

func checkoutDeadline(ctx context.Context, db *mongo.Database, user bson.M, req *dto.CheckoutRequest) (time.Time, int) {
	parent, status := checkoutParent(ctx, db, strings.TrimSpace(req.SourceID))
	if status != 200 {
		return time.Time{}, status
	}
	if text(parent, "workspaceGroupId") != text(user, "workspaceGroupId") {
		return time.Time{}, 404
	}
	ids := map[string]bool{}
	for _, item := range req.BasketItems {
		if item != nil {
			ids[cmp.Or(strings.TrimSpace(item.SlotSourceID), strings.TrimSpace(req.SlotSourceID))] = true
		}
	}
	if len(ids) == 0 {
		ids[""] = true
	}
	var earliest int64
	for id := range ids {
		slot, status := checkoutSlot(ctx, db, parent, id)
		if status != 200 {
			return time.Time{}, status
		}
		if slot == nil {
			slot = parent
		}
		start := util.SortableDate(text(slot, "startAtIso"))
		if start <= 0 {
			return time.Time{}, 422
		}
		if earliest == 0 || start < earliest {
			earliest = start
		}
	}
	lead := 0
	if pricing, ok := parent["pricing"].(bson.M); ok && pricing["enabled"] != false && parent["paymentDeadlineEnabled"] != false {
		lead = 4
		if parent["paymentDeadlineHours"] != nil {
			lead = accounts.Count(parent["paymentDeadlineHours"])
		}
	}
	return time.UnixMilli(earliest - int64(lead)*3600000).UTC(), 200
}

const InvalidPromoKey = "event.checkout.promo.invalid"

type PromoValidation struct {
	Valid      bool                     `json:"valid"`
	Code       string                   `json:"code"`
	PromoCode  *shared.PricingPromoCode `json:"promoCode"`
	Effect     *string                  `json:"effect"`
	Message    *string                  `json:"message"`
	MessageKey *string                  `json:"messageKey"`
}

func pricingText(v *string) string {
	if v == nil {
		return ""
	}
	return strings.TrimSpace(*v)
}
func configuredPromos(cfg *shared.PricingConfig) map[string]shared.PricingPromoCode {
	if cfg == nil || cfg.Enabled != nil && !*cfg.Enabled || cfg.Audience == nil || cfg.Audience.Enabled == nil || !*cfg.Audience.Enabled {
		return nil
	}
	codes := map[string]shared.PricingPromoCode{}
	for _, p := range cfg.Audience.PromoCodes {
		code := strings.ToUpper(pricingText(p.Code))
		if _, exists := codes[code]; code == "" || exists {
			continue
		}
		p.Code = &code
		p.ID = optional(pricingText(p.ID))
		codes[code] = p
	}
	return codes
}
func ValidatePromo(ctx context.Context, db *mongo.Database, user bson.M, source, code string) (*PromoValidation, int) {
	source = strings.TrimSpace(source)
	if source == "" {
		return nil, 400
	}
	parent, status := checkoutParent(ctx, db, source)
	if status != 200 {
		return nil, status
	}
	if text(parent, "workspaceGroupId") != text(user, "workspaceGroupId") {
		return nil, 404
	}
	cfg, err := price.ReadPricing(parent)
	if err != nil {
		return nil, 503
	}
	code = strings.ToUpper(strings.TrimSpace(code))
	promo, ok := configuredPromos(cfg)[code]
	if !ok {
		return &PromoValidation{Code: code, MessageKey: new(InvalidPromoKey)}, 200
	}
	_, effect := price.PricingAdjustment(0, promo.Action, false)
	return &PromoValidation{Valid: true, Code: code, PromoCode: &promo, Effect: &effect}, 200
}

type checkoutQuote struct {
	item *dto.CheckoutBasketItem
	slot bson.M
}

func quoteSlot(parent, slot bson.M) price.SlotPricing {
	row := slot
	if row == nil {
		row = parent
	}
	return price.SlotPricing{Template: text(slot, "slotTemplateId"), StartsAt: cmp.Or(text(slot, "startAtIso"), text(parent, "startAtIso")),
		Capacity: accounts.Count(row["capacityTotal"]), Accepted: accounts.Count(row["acceptedMembers"])}
}

func pricedItem(parent, slot bson.M, item dto.CheckoutBasketItem, kind, id, label, detail, state string, p price.PricingSnapshot) *dto.CheckoutBasketItem {
	item.SourceID = text(parent, "sourceId")
	item.SlotSourceID = text(slot, "id")
	item.SlotTemplateID = text(slot, "slotTemplateId")
	if date := text(slot, "startAtIso"); len(date) >= 10 {
		item.SelectedDateKey = date[:10]
	} else {
		item.SelectedDateKey = strings.TrimSpace(item.SelectedDateKey)
	}
	item.Kind = kind
	item.ID = util.FirstNonBlank(item.ID, id+":"+cmp.Or(item.SlotSourceID, "main"))
	item.ResourceType = ""
	item.Label, item.Detail = label, detail
	item.Amount, item.Currency, item.Quantity, item.PricingSummaryRows = p.Amount, p.Currency, 1, p.Rows
	item.Status = util.FirstNonBlank(item.Status, state, "draft")
	item.ResultState = util.FirstNonBlank(item.ResultState, "pending")
	return &item
}
func mainQuote(parent, slot bson.M, item dto.CheckoutBasketItem, state string, cfg *shared.PricingConfig, vip bool, promos []shared.PricingPromoCode, now time.Time) checkoutQuote {
	s := quoteSlot(parent, slot)
	s.VIPEligible = vip
	if s.Template != "" {
		s.BaseKey = "base:" + s.Template
		s.BaseLabel = "pricing.slot.base.price"
	}
	p := price.CalculateSlotPricing(cfg, s, now)
	for _, promo := range promos {
		before := p.Amount
		next, detail := price.PricingAdjustment(before, promo.Action, false)
		p.Amount = next
		p.Rows = append(p.Rows, dto.PricingSummaryRow{Key: "promo:" + cmp.Or(pricingText(promo.ID), pricingText(promo.Code)), Label: "pricing.promo.code", Detail: &detail, Amount: new(price.RoundMoney(next - before)), Currency: p.Currency, Multiplier: 1})
	}
	p = p.FinishRounding(cfg, "rounding")
	item.SubEventID = ""
	return checkoutQuote{item: pricedItem(parent, slot, item, "event", "event:"+text(parent, "sourceId"), cmp.Or(text(parent, "title"), "Event"), cmp.Or(text(slot, "timeframe"), text(parent, "timeframe")), state, p), slot: slot}
}
func optionalDefinition(parent bson.M, template, id string) bson.M {
	find := func(src bson.M) bson.M {
		defs, _ := src["subEventDefinitions"].(bson.A)
		for _, v := range defs {
			if d, ok := v.(bson.M); ok && text(d, "id") == id {
				return d
			}
		}
		return nil
	}
	if d := find(parent); d != nil {
		return d
	}
	templates, _ := parent["slotTemplates"].(bson.A)
	for _, v := range templates {
		t, _ := v.(bson.M)
		if template != "" && text(t, "id") != template {
			continue
		}
		if d := find(t); d != nil {
			return d
		}
	}
	return nil
}
func optionalQuote(parent bson.M, quotes []checkoutQuote, item dto.CheckoutBasketItem, state string, now time.Time) (*dto.CheckoutBasketItem, int) {
	id, slotID := strings.TrimSpace(item.SubEventID), strings.TrimSpace(item.SlotSourceID)
	if id == "" || slotID == "" && len(quotes) != 1 {
		return nil, 422
	}
	for _, q := range quotes {
		if slotID != "" && slotID != q.item.SlotSourceID {
			continue
		}
		d := optionalDefinition(parent, q.item.SlotTemplateID, id)
		if d["optional"] != true {
			return nil, 422
		}
		cfg, err := price.ReadPricing(d)
		if err != nil {
			return nil, 503
		}
		s := quoteSlot(parent, q.slot)
		s.BaseKey = "subevent:" + id + ":base"
		s.BaseLabel = cmp.Or(text(d, "name"), "event.checkout.optional.sub.event")
		p := price.CalculateSlotPricing(cfg, s, now).FinishRounding(cfg, "rounding")
		if cfg == nil {
			p.Currency = quotes[0].item.Currency
		}
		item.SubEventID = id
		return pricedItem(parent, q.slot, item, "sub_event", "subevent:"+id, cmp.Or(text(d, "name"), "Optional sub event"), cmp.Or(text(d, "description"), text(q.slot, "timeframe")), state, p), 200
	}
	return nil, 422
}

func resourceQuote(item dto.CheckoutBasketItem, source, state, currency string) *dto.CheckoutBasketItem {
	item.ID = strings.TrimSpace(item.ID)
	item.Kind = "resource"
	item.SourceID = source
	item.SlotSourceID = strings.TrimSpace(item.SlotSourceID)
	item.SlotTemplateID = strings.TrimSpace(item.SlotTemplateID)
	item.SelectedDateKey = strings.TrimSpace(item.SelectedDateKey)
	item.SubEventID = strings.TrimSpace(item.SubEventID)
	item.ResourceType = strings.TrimSpace(item.ResourceType)
	item.Label = util.FirstNonBlank(item.Label, "Resource request")
	item.Detail = strings.TrimSpace(item.Detail)
	item.Amount, item.Currency, item.Quantity, item.PricingSummaryRows = 0, currency, max(1, item.Quantity), []dto.PricingSummaryRow{}
	item.Status = util.FirstNonBlank(item.Status, state, "draft")
	item.ResultState = util.FirstNonBlank(item.ResultState, "pending")
	item.CheckoutSessionID = strings.TrimSpace(item.CheckoutSessionID)
	item.CreatedAtISO = strings.TrimSpace(item.CreatedAtISO)
	item.UpdatedAtISO = strings.TrimSpace(item.UpdatedAtISO)
	item.ExpiresAtISO = strings.TrimSpace(item.ExpiresAtISO)
	return &item
}
func checkoutLine(item *dto.CheckoutBasketItem) dto.CheckoutLineItem {
	return dto.CheckoutLineItem{ID: item.ID, Kind: item.Kind, Label: item.Label, Detail: item.Detail, Amount: price.RoundMoney(item.Amount * float64(max(1, item.Quantity))), Currency: item.Currency}
}

// RepriceCheckout rebuilds the order from the event, invitation and selected slot definitions.
func RepriceCheckout(ctx context.Context, db *mongo.Database, user bson.M, req dto.CheckoutRequest) (*dto.CheckoutRequest, int) {
	req.UserID = text(user, "userId")
	req.SourceID = strings.TrimSpace(req.SourceID)
	if req.SourceID == "" || req.UserID == "" {
		return nil, 400
	}
	parent, status := checkoutParent(ctx, db, req.SourceID)
	if status != 200 {
		if status == 404 {
			for _, item := range req.BasketItems {
				if item != nil && (strings.TrimSpace(item.Kind) == "event" || strings.TrimSpace(item.Kind) == "sub_event") {
					return nil, 404
				}
			}
			return &req, 200
		}
		return nil, status
	}
	if text(parent, "workspaceGroupId") != text(user, "workspaceGroupId") {
		return nil, 404
	}
	if text(parent, "cancelledAtIso") != "" {
		return nil, 409
	}
	source := text(parent, "sourceId")
	slotID := strings.TrimSpace(req.SlotSourceID)
	if slotID == "" && source != req.SourceID {
		slotID = req.SourceID
	}
	req.SourceID = source
	cfg, err := price.ReadPricing(parent)
	if err != nil {
		return nil, 503
	}
	vip, err := events.VIPPricingOffer(ctx, db, source, req.UserID)
	if err != nil {
		return nil, 503
	}
	codes := make([]string, 0, len(req.AppliedPromoCodes))
	for _, code := range req.AppliedPromoCodes {
		codes = append(codes, strings.ToUpper(code))
	}
	req.AppliedPromoCodes = util.DistinctIDs(codes)
	configured := configuredPromos(cfg)
	promos := make([]shared.PricingPromoCode, 0, len(req.AppliedPromoCodes))
	for _, code := range req.AppliedPromoCodes {
		p, ok := configured[code]
		if !ok {
			return nil, 422
		}
		promos = append(promos, p)
	}
	if vip != nil {
		cfg = vip
	}
	now := time.Now()
	incoming := req.BasketItems
	var main []dto.CheckoutBasketItem
	var derived []string
	optional := append([]string{}, req.OptionalSubEventIDs...)
	for _, item := range incoming {
		if item == nil {
			continue
		}
		switch strings.TrimSpace(item.Kind) {
		case "event":
			main = append(main, *item)
		case "sub_event":
			derived = append(derived, item.SlotSourceID)
			optional = append(optional, item.SubEventID)
		}
	}
	req.OptionalSubEventIDs = util.DistinctIDs(optional)
	implicit := len(main) == 0
	if implicit {
		for _, id := range util.DistinctIDs(derived) {
			main = append(main, dto.CheckoutBasketItem{SlotSourceID: id})
		}
		if len(main) == 0 {
			main = append(main, dto.CheckoutBasketItem{})
		}
	}
	req.CheckoutState = strings.TrimSpace(req.CheckoutState)
	req.AcceptedPolicyIDs = util.DistinctIDs(req.AcceptedPolicyIDs)
	req.SlotSourceID = ""
	req.BasketItems = []*dto.CheckoutBasketItem{}
	quotes := make([]checkoutQuote, 0, len(main))
	for _, item := range main {
		slot, status := checkoutSlot(ctx, db, parent, util.FirstNonBlank(item.SlotSourceID, slotID))
		if status != 200 {
			return nil, status
		}
		q := mainQuote(parent, slot, item, req.CheckoutState, cfg, vip != nil, promos, now)
		quotes = append(quotes, q)
		if req.SlotSourceID == "" {
			req.SlotSourceID = q.item.SlotSourceID
		}
		if implicit {
			req.BasketItems = append(req.BasketItems, q.item)
		}
	}
	req.Currency = quotes[0].item.Currency
	represented := map[string]bool{}
	index := 0
	for _, item := range incoming {
		if item == nil {
			continue
		}
		switch strings.TrimSpace(item.Kind) {
		case "event":
			req.BasketItems = append(req.BasketItems, quotes[index].item)
			index++
		case "sub_event":
			sub, status := optionalQuote(parent, quotes, *item, req.CheckoutState, now)
			if status != 200 {
				return nil, status
			}
			req.BasketItems = append(req.BasketItems, sub)
			represented[sub.SubEventID] = true
		case "resource":
			if strings.TrimSpace(item.ID) != "" {
				req.BasketItems = append(req.BasketItems, resourceQuote(*item, source, req.CheckoutState, req.Currency))
			}
		}
	}
	for _, id := range req.OptionalSubEventIDs {
		if represented[id] {
			continue
		}
		sub, status := optionalQuote(parent, quotes, dto.CheckoutBasketItem{SubEventID: id}, req.CheckoutState, now)
		if status != 200 {
			return nil, status
		}
		req.BasketItems = append(req.BasketItems, sub)
	}
	req.TotalAmount = 0
	req.LineItems = []dto.CheckoutLineItem{}
	req.PricingSummaryRows = []dto.PricingSummaryRow{}
	for _, item := range req.BasketItems {
		if item.Amount > 0 && !strings.EqualFold(req.Currency, cmp.Or(item.Currency, req.Currency)) {
			return nil, 422
		}
		line := checkoutLine(item)
		req.TotalAmount += line.Amount
		req.LineItems = append(req.LineItems, line)
		req.PricingSummaryRows = append(req.PricingSummaryRows, item.PricingSummaryRows...)
	}
	req.TotalAmount = price.RoundMoney(req.TotalAmount)
	return &req, 200
}

func InvitationPricing(ctx context.Context, db *mongo.Database, id, uid string) (*shared.PricingConfig, int) {
	parent, code := checkoutParent(ctx, db, id)
	if code == 404 {
		return nil, 200
	}
	if code != 200 {
		return nil, code
	}
	offer, err := events.VIPPricingOffer(ctx, db, text(parent, "sourceId"), strings.TrimSpace(uid))
	if err != nil {
		return nil, 503
	}
	return offer, 200
}
