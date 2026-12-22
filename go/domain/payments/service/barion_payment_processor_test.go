package service

import (
	"encoding/json"
	"testing"
)

func TestBarionRefundSplit(t *testing.T) {
	transactions := []barionTransaction{
		{TransactionID: "fee", TransactionType: "Commission", Total: "0.5"},
		{TransactionID: "card", TransactionType: "CardPayment", Total: "12.3456"},
		{TransactionID: "transfer", TransactionType: "BankTransferPayment", Total: "5.00"},
	}
	for range 2 {
		items, code := barionAllocation(transactions, 13.00, "booking")
		if code != 200 || len(items) != 2 {
			t.Fatalf("got %d, split %v", code, items)
		}
		for i, want := range []struct {
			id, key string
			amount  float64
		}{
			{"card", "myscoutee-refund-booking-0", 12.3456},
			{"transfer", "myscoutee-refund-booking-1", 0.6544},
		} {
			part := items[i]
			if part["TransactionId"] != want.id || part["POSTransactionId"] != want.key || part["AmountToRefund"] != want.amount {
				t.Fatalf("refund part %d = %v, want %+v", i, part, want)
			}
		}
	}
}

func TestBarionRefundRejectsInvalidAllocation(t *testing.T) {
	for _, tc := range []struct {
		name, id string
		paid     json.Number
		refund   float64
		code     int
	}{
		{"exceeds capture", "tx", "1.00", 1.01, 400},
		{"negative refund", "tx", "1.00", -1, 400},
		{"too many decimals", "tx", "1.00", 0.00001, 400},
		{"no transaction id", " ", "1.00", 1, 502},
		{"invalid provider total", "tx", "invalid", 1, 502},
	} {
		t.Run(tc.name, func(t *testing.T) {
			tx := barionTransaction{TransactionID: tc.id, TransactionType: "Shop", Total: tc.paid}
			items, code := barionAllocation([]barionTransaction{tx}, tc.refund, "booking")
			if code != tc.code || len(items) != 0 {
				t.Fatalf("got %d and %v, want %d without a partial refund", code, items, tc.code)
			}
		})
	}
}
