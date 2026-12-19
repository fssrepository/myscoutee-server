package service

import (
	"cmp"
	"strconv"
	"strings"
	"time"

	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	shared "github.com/fssrepository/myscoutee-server/go/common/dto"
	price "github.com/fssrepository/myscoutee-server/go/domain/payments/api"
	"go.mongodb.org/mongo-driver/v2/bson"
)

type RefundPreview struct {
	noPolicy         bool
	PaidAmount       float64  `json:"paidAmount"`
	RefundableAmount float64  `json:"refundableAmount"`
	RetainedAmount   float64  `json:"retainedAmount"`
	Currency         string   `json:"currency"`
	Status           string   `json:"status"`
	RuleID           *string  `json:"ruleId"`
	RuleOffsetUnit   *string  `json:"ruleOffsetUnit"`
	RuleOffsetValue  *int32   `json:"ruleOffsetValue"`
	RefundKind       *string  `json:"refundKind"`
	RefundValue      *float64 `json:"refundValue"`
	RuleDescription  string   `json:"ruleDescription"`
}

func paymentTime(value string) *time.Time {
	value = strings.TrimSpace(value)
	if at := util.ParseExactInstant(value); at != nil {
		return at
	}
	if len(value) == 16 {
		return util.ParseExactInstant(value + ":00Z")
	}
	return util.ParseExactInstant(value + "Z")
}
func refundOffset(rule shared.PricingCancellationRule) int32 {
	if rule.OffsetValue == nil {
		return 0
	}
	return max(0, *rule.OffsetValue)
}
func refundAmount(value *float64) float64 {
	if value == nil {
		return 0
	}
	return price.RoundMoney(max(0, *value))
}
func refundDeadline(start time.Time, rule shared.PricingCancellationRule) time.Time {
	n := int(refundOffset(rule))
	switch pricingText(rule.OffsetUnit) {
	case "hours":
		return start.AddDate(0, 0, -n/24).Add(-time.Duration(n%24) * time.Hour)
	case "weeks":
		return start.AddDate(0, 0, -n*7)
	case "months":
		// Subtract calendar months with Java's end-of-month clamping.
		first := start.AddDate(0, -n, 1-start.Day())
		lastDay := first.AddDate(0, 1, -1).Day()
		return first.AddDate(0, 0, min(start.Day(), lastDay)-1)
	default:
		return start.AddDate(0, 0, -n)
	}
}
func refundRule(rules []shared.PricingCancellationRule, start, at time.Time) *shared.PricingCancellationRule {
	var best *shared.PricingCancellationRule
	var deadline time.Time
	for i, r := range rules {
		due := refundDeadline(start, r)
		if !at.After(due) && (best == nil || due.Before(deadline)) {
			best, deadline = &rules[i], due
		}
	}
	return best
}
func (p *RefundPreview) applyRule(r *shared.PricingCancellationRule) {
	p.RuleOffsetUnit = new(cmp.Or(pricingText(r.OffsetUnit), "days"))
	p.RuleOffsetValue = new(refundOffset(*r))
	p.RefundKind = new(cmp.Or(pricingText(r.RefundKind), "percent"))
	p.RefundValue = r.RefundValue
}
func (p *RefundPreview) setRefund(amount float64) {
	p.RefundableAmount = amount
	p.RetainedAmount = price.RoundMoney(max(0, p.PaidAmount-amount))
	if amount <= 0 {
		p.Status = "not_eligible"
	} else if amount >= p.PaidAmount {
		p.Status = "full"
	} else {
		p.Status = "partial"
	}
}
func paymentRefundPreview(row bson.M, policy *shared.PricingCancellationPolicy, now time.Time, useStored bool) RefundPreview {
	paid := refundAmount(storedAmount(row, "amount"))
	p := RefundPreview{PaidAmount: paid, RetainedAmount: paid, Currency: strings.ToUpper(cmp.Or(text(row, "currency"), "USD")), Status: "not_eligible"}
	refunded := refundAmount(storedAmount(row, "refundedAmount"))
	request, status := text(row, "refundRequestStatus"), strings.ToLower(text(row, "status"))
	finalized := refunded > 0 && (status == "released" || status == "refunded" || status == "partially_refunded")
	if useStored && row["refundedAmount"] != nil && (request == "pending" || request == "approved" || finalized) {
		p.setRefund(min(paid, refunded))
		p.Currency = strings.ToUpper(cmp.Or(text(row, "refundCurrency"), p.Currency))
		id := text(row, "refundRuleId")
		p.RuleID = optional(id)
		if policy != nil && id != "" {
			for _, rule := range policy.Rules {
				if id == pricingText(rule.ID) {
					p.applyRule(&rule)
					break
				}
			}
		}
		p.RuleDescription = cmp.Or(text(row, "refundNote"), "The recorded refund amount was returned to the payer.")
		return p
	}
	if paid <= 0 {
		p.Status = "none"
		p.RuleDescription = "This payment has no refundable amount."
		return p
	}
	if row["fulfillmentKind"] == "cash-receipt" {
		remaining := max(0, paid-refunded)
		if row["status"] == "deleted" {
			remaining = 0
		}
		p.setRefund(remaining)
		if remaining > 0 {
			p.Status = "full"
		}
		p.RuleID = new("cash-receipt")
		p.RefundKind = new("full")
		p.RefundValue = new(100.0)
		p.RuleDescription = "Cash receipt refund."
		return p
	}
	start := paymentTime(text(row, "bookingStartAtIso"))
	if policy == nil || policy.Enabled == nil || !*policy.Enabled || start == nil {
		p.noPolicy = true
		p.RuleDescription = "No cancellation refund policy applies to this payment."
		return p
	}
	rule := refundRule(policy.Rules, *start, now)
	if rule == nil {
		p.RuleDescription = "The refund request is outside the configured refund windows."
		return p
	}
	p.applyRule(rule)
	p.RuleID = optional(pricingText(rule.ID))
	window := strconv.Itoa(int(*p.RuleOffsetValue)) + " " + *p.RuleOffsetUnit + " before start"
	value := refundAmount(rule.RefundValue)
	switch *p.RefundKind {
	case "full":
		p.setRefund(paid)
		p.RuleDescription = "Full refund when requested at least " + window + "."
	case "fixed_amount":
		p.setRefund(min(paid, value))
		p.RuleDescription = "Refund " + price.PriceNumber(value) + " when requested at least " + window + "."
	case "none":
		p.setRefund(0)
		p.RuleDescription = "No refund under the " + window + " rule."
	default:
		p.setRefund(price.RoundMoney(paid * min(100, value) / 100))
		p.RuleDescription = "Refund " + price.PriceNumber(value) + "% when requested at least " + window + "."
	}
	return p
}
