package service

import (
	"testing"
	"time"

	shared "github.com/fssrepository/myscoutee-server/go/common/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/events/dto"
	"go.mongodb.org/mongo-driver/v2/bson"
)

func TestRefundWindows(t *testing.T) {
	policy := &shared.PricingCancellationPolicy{Enabled: new(true), Rules: []shared.PricingCancellationRule{
		{ID: new("late"), OffsetValue: new(int32(24)), OffsetUnit: new("hours"), RefundKind: new("percent"), RefundValue: new(25.0)},
		{ID: new("early"), OffsetValue: new(int32(1)), OffsetUnit: new("months"), RefundKind: new("full")},
	}}
	row := bson.M{"amount": 49.99, "currency": "eur", "bookingStartAtIso": "2028-03-31T12:00:00Z"}
	for _, tc := range []struct {
		name, instant, rule, status string
		refund, retained            float64
	}{
		{"earliest qualifying rule at leap day", "2028-02-29T12:00:00Z", "early", "full", 49.99, 0},
		{"after early window", "2028-02-29T12:00:01Z", "late", "partial", 12.5, 37.49},
		{"inclusive last deadline with offset", "2028-03-30T14:00:00+02:00", "late", "partial", 12.5, 37.49},
		{"after final window", "2028-03-30T12:00:01Z", "", "not_eligible", 0, 49.99},
	} {
		t.Run(tc.name, func(t *testing.T) {
			at, err := time.Parse(time.RFC3339, tc.instant)
			if err != nil {
				t.Fatal(err)
			}
			p := paymentRefundPreview(row, policy, at, false)
			if p.Status != tc.status || p.Currency != "EUR" || p.RefundableAmount != tc.refund || p.RetainedAmount != tc.retained || (p.RuleID == nil) != (tc.rule == "") || p.RuleID != nil && *p.RuleID != tc.rule {
				t.Fatalf("incorrect refund: %+v", p)
			}
		})
	}
}

func TestRecordedRefundSurvivesPolicyChange(t *testing.T) {
	row := bson.M{"amount": 80.0, "currency": "EUR", "refundedAmount": 15.0, "refundRuleId": "previous", "refundRequestStatus": "approved", "bookingStartAtIso": "2030-07-01T10:00:00Z"}
	policy := &shared.PricingCancellationPolicy{Enabled: new(true), Rules: []shared.PricingCancellationRule{{ID: new("new"), RefundKind: new("full")}}}
	p := paymentRefundPreview(row, policy, time.Date(2030, 6, 1, 0, 0, 0, 0, time.UTC), true)
	if p.RefundableAmount != 15 || p.RetainedAmount != 65 || p.RuleID == nil || *p.RuleID != "previous" {
		t.Fatalf("recorded refund was repriced: %+v", p)
	}
}

func TestAdditionalRefundPlansOnlyOutstandingAmount(t *testing.T) {
	row := bson.M{"_id": "original", "amount": 49.99, "refundedAmount": 12.5}
	for range 2 {
		planRefund(row, 49.99)
		if row["gatewayRefundAmount"] != 37.49 || row["gatewayRefundTargetAmount"] != 49.99 || row["gatewayRefundOperationKey"] != "refund-request:original:4999" {
			t.Fatalf("invalid additional refund: %v", row)
		}
	}
}

func TestCheckoutRetryMustMatchOriginalPayment(t *testing.T) {
	for _, tc := range []struct {
		name, payer, source, currency string
		original, total               float64
		want                          bool
	}{
		{"same quote", "payer", "event", " eur ", 42.50, 42.50, true},
		{"other payer", "other", "event", "EUR", 42.50, 42.50, false},
		{"other event", "payer", "other", "EUR", 42.50, 42.50, false},
		{"other currency", "payer", "event", "USD", 42.50, 42.50, false},
		{"one cent difference", "payer", "event", "EUR", 42.50, 42.49, false},
		{"paid to free", "payer", "event", "EUR", 42.50, 0, false},
		{"free to paid", "payer", "event", "EUR", 0, 42.50, false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			stored := bson.M{"userId": "payer", "sourceId": "event", "currency": "EUR", "amount": tc.original}
			quote := dto.CheckoutRequest{UserID: tc.payer, SourceID: tc.source, Currency: tc.currency, TotalAmount: tc.total}
			if got := compatiblePayment(stored, &quote); got != tc.want {
				t.Fatalf("compatiblePayment = %t, want %t", got, tc.want)
			}
		})
	}
}

func TestGatewayTransitions(t *testing.T) {
	for _, tc := range []struct {
		from, to string
		allowed  bool
	}{
		{"customer_action_required", "authorized", true},
		{"authorized", "captured", true},
		{"authorized", "released", true},
		{"authorized", "payment_method_ready", false},
		{"captured", "authorized", false},
		{"captured", "failed", false},
		{"released", "captured", false},
		{"expired", "captured", false},
	} {
		t.Run(tc.from+" to "+tc.to, func(t *testing.T) {
			if got := allowedGatewayTransition(tc.from, tc.to); got != tc.allowed {
				t.Fatalf("allowed = %t, want %t", got, tc.allowed)
			}
		})
	}
}
