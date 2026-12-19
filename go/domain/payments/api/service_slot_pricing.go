package api

import (
	"go.mongodb.org/mongo-driver/v2/bson"
	"math"
	"slices"
	"strconv"
	"strings"
	"time"

	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"github.com/fssrepository/myscoutee-server/go/common/dto"
	events "github.com/fssrepository/myscoutee-server/go/domain/events/dto"
)

type PricingSnapshot struct {
	Amount   float64
	Currency string
	Rows     []events.PricingSummaryRow
}
type SlotPricing struct {
	RequestedTemplate, Template, StartsAt, BaseKey, BaseLabel string
	Capacity, Accepted                                        int
	VIPEligible                                               bool
}

func priceText(value *string) string {
	if value == nil {
		return ""
	}
	return strings.TrimSpace(*value)
}
func priceValue(value *float64) float64 {
	if value == nil || math.IsNaN(*value) || math.IsInf(*value, 0) {
		return 0
	}
	return max(0, *value)
}
func enabled(flag *bool) bool           { return flag != nil && *flag }
func RoundMoney(amount float64) float64 { return math.Floor(amount*100+0.5) / 100 }
func priceNumber(v float64) string      { return PriceNumber(RoundMoney(v)) }
func PriceNumber(value float64) string {
	if math.Abs(value) >= 1e7 || value != 0 && math.Abs(value) < 1e-3 {
		parts := strings.Split(strconv.FormatFloat(value, 'E', -1, 64), "E")
		exp, _ := strconv.Atoi(parts[1])
		if !strings.Contains(parts[0], ".") {
			parts[0] += ".0"
		}
		return parts[0] + "E" + strconv.Itoa(exp)
	}
	s := strconv.FormatFloat(value, 'f', -1, 64)
	if !strings.Contains(s, ".") {
		s += ".0"
	}
	return s
}
func (p *PricingSnapshot) add(key, label string, detail *string, amount float64) {
	p.Rows = append(p.Rows, events.PricingSummaryRow{Key: key, Label: label, Detail: detail, Amount: new(RoundMoney(amount)), Currency: p.Currency, Multiplier: 1})
}
func PricingAdjustment(before float64, action *dto.PricingAction, preview bool) (float64, string) {
	amount := before
	value := 0.0
	op := ""
	if action != nil {
		op = priceText(action.Kind)
		value = pricingValue(action.Value, preview)
	}
	n := priceNumber(value)
	detail := "+" + n + "%"
	switch op {
	case "set_exact_price":
		amount = value
		detail = "= " + n
		if preview {
			detail = "Set to " + n
		}
	case "increase_amount":
		amount += value
		detail = "+" + n
	case "decrease_amount":
		amount -= value
		detail = "-" + n
	case "decrease_percent":
		amount *= 1 - value/100
		detail = "-" + n + "%"
	default:
		amount *= 1 + value/100
	}
	if action == nil && !preview {
		amount = RoundMoney(before)
	}
	amount = max(0, amount)
	return amount, detail
}
func (p *PricingSnapshot) apply(kind string, id *string, action *dto.PricingAction, preview bool) {
	before := p.Amount
	next, detail := PricingAdjustment(before, action, preview)
	p.Amount = next
	key, label := priceText(id), "pricing."+kind+".adjustment"
	if preview {
		if key == "" {
			key = util.UUID()
		}
		label = "Demand pricing"
		if kind == "time" {
			label = "Time pricing"
		}
	}
	p.add(kind+":"+util.FirstNonBlank(key, "rule"), label, &detail, p.Amount-before)
}
func appliesToSlot(scope *string, ids []string, template string) bool {
	return priceText(scope) != "selected_slots" || template != "" && slices.ContainsFunc(ids, func(id string) bool { return strings.TrimSpace(id) == template })
}
func matchesTimeRule(rule dto.PricingTimeRule, hours float64, template, start string) bool {
	if !appliesToSlot(rule.AppliesTo, rule.SlotIDs, template) {
		return false
	}
	if priceText(rule.Trigger) == "specific_date" {
		from, to := priceText(rule.SpecificDateStart), priceText(rule.SpecificDateEnd)
		return len(start) >= 10 && from != "" && to != "" && start[:10] >= from && start[:10] <= to
	}
	window := 0.0
	if rule.OffsetValue != nil {
		window = max(0, float64(*rule.OffsetValue))
	}
	if priceText(rule.Trigger) != "hours_before_start" {
		window *= 24
	}
	return hours <= window
}
func CalculateSlotPricing(cfg *dto.PricingConfig, slot SlotPricing, now time.Time) PricingSnapshot {
	return calculateSlotPricing(cfg, slot, now, false)
}
func PreviewSlotPricing(cfg *dto.PricingConfig, slot SlotPricing, now time.Time) PricingSnapshot {
	slot.VIPEligible = false
	slot.BaseKey, slot.BaseLabel = "base", "Base price"
	if template := strings.TrimSpace(slot.Template); template != "" {
		slot.BaseKey, slot.BaseLabel = "base:"+template, "Slot base price"
	}
	p := calculateSlotPricing(cfg, slot, now, true)
	p.Amount = RoundMoney(p.Amount)
	return p
}
func pricingValue(v *float64, preview bool) float64 {
	if preview && v != nil {
		return *v
	}
	return priceValue(v)
}
func calculateSlotPricing(cfg *dto.PricingConfig, slot SlotPricing, now time.Time, preview bool) PricingSnapshot {
	p := PricingSnapshot{Currency: "USD", Rows: []events.PricingSummaryRow{}}
	if cfg == nil {
		return p
	}
	if currency := priceText(cfg.Currency); currency != "" {
		p.Currency = strings.ToUpper(currency)
	}
	if cfg.Enabled != nil && !*cfg.Enabled {
		return p
	}
	template := util.FirstNonBlank(slot.RequestedTemplate, slot.Template)
	p.Amount = pricingValue(cfg.BasePrice, preview)
	if template != "" && enabled(cfg.SlotPricingEnabled) {
		for _, o := range cfg.SlotOverrides {
			if priceText(o.SlotID) == template && o.Price != nil {
				p.Amount = pricingValue(o.Price, preview)
				break
			}
		}
	}
	vip := slot.VIPEligible && cfg.Audience != nil && enabled(cfg.Audience.Enabled)
	if vip && cfg.Audience.VipPrice != nil {
		p.Amount = priceValue(cfg.Audience.VipPrice)
		slot.BaseLabel = "pricing.vip.price"
	}
	p.add(util.FirstNonBlank(slot.BaseKey, "base"), util.FirstNonBlank(slot.BaseLabel, "pricing.base.price"), nil, p.Amount)
	mode := strings.ToLower(priceText(cfg.Mode))
	if !vip && (mode == "demand-based" || mode == "hybrid") && enabled(cfg.DemandRulesEnabled) {
		filled := 0
		if slot.Capacity > 0 {
			filled = int(math.Round(float64(max(0, slot.Accepted)) / float64(slot.Capacity) * 100))
		}
		for _, r := range cfg.DemandRules {
			if !appliesToSlot(r.AppliesTo, r.SlotIDs, template) {
				continue
			}
			threshold := 0
			if r.CapacityFilledPercent != nil {
				threshold = max(0, int(*r.CapacityFilledPercent))
			}
			if priceText(r.Operator) == "lte" && filled > threshold || priceText(r.Operator) != "lte" && filled < threshold {
				continue
			}
			p.apply("demand", r.ID, r.Action, preview)
		}
	}
	if !vip && (mode == "time-based" || mode == "hybrid") && enabled(cfg.TimeRulesEnabled) {
		hours := 0.0
		if start := util.ParseExactInstant(slot.StartsAt); start != nil && start.UnixMilli() > 0 {
			hours = max(0, math.Round(float64(start.UnixMilli()-now.UnixMilli())/3600000))
		}
		for _, r := range cfg.TimeRules {
			if matchesTimeRule(r, hours, template, slot.StartsAt) {
				p.apply("time", r.ID, r.Action, preview)
			}
		}
	}
	if vip && cfg.Audience.InviteOnlyDiscountPercent != nil {
		percent := min(100, max(0, int(*cfg.Audience.InviteOnlyDiscountPercent)))
		if percent > 0 {
			before := p.Amount
			p.Amount *= 1 - float64(percent)/100
			detail := "-" + strconv.Itoa(percent) + "%"
			p.add("invitation", "pricing.invite.discount.percent", &detail, p.Amount-before)
		}
	}
	minLabel, maxLabel := "pricing.minimum", "pricing.maximum"
	if preview {
		minLabel, maxLabel = "Minimum price", "Maximum price"
	}
	if cfg.MinPrice != nil && p.Amount < pricingValue(cfg.MinPrice, preview) {
		p.add("min-price", minLabel, nil, pricingValue(cfg.MinPrice, preview)-p.Amount)
		p.Amount = pricingValue(cfg.MinPrice, preview)
	}
	if cfg.MaxPrice != nil && p.Amount > pricingValue(cfg.MaxPrice, preview) {
		p.add("max-price", maxLabel, nil, pricingValue(cfg.MaxPrice, preview)-p.Amount)
		p.Amount = pricingValue(cfg.MaxPrice, preview)
	}
	return p
}
func (p PricingSnapshot) FinishRounding(cfg *dto.PricingConfig, key string) PricingSnapshot {
	rounded := RoundMoney(p.Amount)
	if cfg != nil {
		switch priceText(cfg.Rounding) {
		case "whole":
			rounded = math.Round(p.Amount)
		case "half":
			rounded = math.Round(p.Amount*2) / 2
		}
	}
	if rounded != p.Amount {
		p.add(util.FirstNonBlank(key, "rounding"), "pricing.rounding", nil, rounded-p.Amount)
	}
	p.Amount = RoundMoney(rounded)
	return p
}
func QuoteServiceSlot(cfg *dto.PricingConfig, template, start string, occupied int, now time.Time) PricingSnapshot {
	return CalculateSlotPricing(cfg, SlotPricing{Template: template, StartsAt: start, Capacity: 1, Accepted: occupied}, now).FinishRounding(cfg, "rounding")
}
func ReadPricing(row bson.M) (*dto.PricingConfig, error) {
	if row["pricing"] == nil {
		return nil, nil
	}
	raw, err := bson.Marshal(row["pricing"])
	if err != nil {
		return nil, err
	}
	var cfg dto.PricingConfig
	if err = bson.Unmarshal(raw, &cfg); err != nil {
		return nil, err
	}
	return &cfg, nil
}
