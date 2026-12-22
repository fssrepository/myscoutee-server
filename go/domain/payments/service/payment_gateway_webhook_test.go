package service

import (
	"crypto/hmac"
	"crypto/sha256"
	"fmt"
	"testing"
	"time"
)

func TestStripeWebhookValidatesOriginalBodyAndRealm(t *testing.T) {
	t.Setenv("PAYMENT_STRIPE_WEBHOOK_SECRET", "live-fixture")
	t.Setenv("PAYMENT_SIMULATOR_WEBHOOK_SECRET", "demo-fixture")
	// An unrelated object is acknowledged without a payment lookup.
	const body = `{"api_version":"2023-10-16","data":{"object":{"object":"customer"}}}`
	now := time.Now().Unix()
	header := func(secret string, at int64) string {
		mac := hmac.New(sha256.New, []byte(secret))
		fmt.Fprintf(mac, "%d.%s", at, body)
		return fmt.Sprintf("t=%d,v1=%x", at, mac.Sum(nil))
	}
	live, demo := header("live-fixture", now), header("demo-fixture", now)
	for _, tc := range []struct {
		name               string
		demo               bool
		payload, signature string
		want               int
	}{
		{"live rotation", false, body, "v1=old," + live, 200},
		{"demo", true, body, demo, 200},
		{"live key on demo", true, body, live, 401},
		{"demo key on live", false, body, demo, 401},
		{"changed bytes", false, body + " ", live, 401},
		{"expired delivery", false, body, header("live-fixture", now-600), 401},
		{"no signature", false, body, "", 401},
	} {
		t.Run(tc.name, func(t *testing.T) {
			payment, code := StripeWebhook(t.Context(), nil, tc.demo, []byte(tc.payload), tc.signature)
			if code != tc.want || payment != nil {
				t.Fatalf("got %d, want %d and no fulfillment", code, tc.want)
			}
		})
	}
}

func TestBarionWebhookRejectsInvalidIDBeforeGatewayLookup(t *testing.T) {
	t.Setenv("PAYMENT_SIMULATOR_ENABLED", "false")
	const invalid = "../paymentstate?POSKey=invalid"
	for _, tc := range []struct {
		name string
		demo bool
	}{
		{"disabled simulator", true},
		{"live without storage", false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			payment, code := BarionWebhook(t.Context(), nil, tc.demo, invalid)
			if code != 400 || payment != nil {
				t.Fatalf("invalid callback returned %d, want 400 without a payment", code)
			}
		})
	}
}
