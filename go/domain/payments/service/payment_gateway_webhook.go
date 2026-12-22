package service

import (
	"context"
	"crypto/hmac"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"os"
	"strconv"
	"strings"
	"time"
)

func stripeSignatureValid(body []byte, header string, demo bool) bool {
	key := "PAYMENT_STRIPE_WEBHOOK_SECRET"
	if demo {
		key = "PAYMENT_SIMULATOR_WEBHOOK_SECRET"
	}
	secret := strings.TrimSpace(os.Getenv(key))
	if secret == "" {
		return false
	}
	stamp := ""
	var signatures []string
	for _, part := range strings.Split(header, ",") {
		k, v, ok := strings.Cut(strings.TrimSpace(part), "=")
		if !ok {
			continue
		}
		switch k {
		case "t":
			if stamp == "" {
				stamp = v
			}
		case "v1":
			signatures = append(signatures, v)
		}
	}
	timestamp, err := strconv.ParseInt(stamp, 10, 64)
	if err != nil || timestamp < time.Now().Unix()-300 {
		return false
	}
	mac := hmac.New(sha256.New, []byte(secret))
	mac.Write([]byte(strconv.FormatInt(timestamp, 10) + "."))
	mac.Write(body)
	expected := hex.EncodeToString(mac.Sum(nil))
	for _, sig := range signatures {
		if hmac.Equal([]byte(expected), []byte(sig)) {
			return true
		}
	}
	return false
}

func StripeWebhook(ctx context.Context, db *mongo.Database, demo bool, body []byte, signature string) (bson.M, int) {
	if !stripeSignatureValid(body, signature, demo) {
		return nil, 401
	}
	var event struct {
		ID      string
		Version string `json:"api_version"`
		Data    struct{ Object json.RawMessage }
	}
	if json.Unmarshal(body, &event) != nil {
		return nil, 400
	}
	// As in the pinned Stripe SDK, don't deserialize unrelated objects or other API versions.
	var object struct {
		Object   string
		Metadata struct {
			Session string `json:"checkout_session_id"`
		}
	}
	if event.Version != "2023-10-16" || json.Unmarshal(event.Data.Object, &object) != nil || object.Object != "payment_intent" {
		return nil, 200
	}
	var intent stripeIntent
	if json.Unmarshal(event.Data.Object, &intent) != nil {
		return nil, 400
	}
	result, status := intent.authorization("")
	if status != 200 {
		return nil, status
	}
	return applyWebhook(ctx, db, demo, object.Metadata.Session, result, "stripe:"+event.ID)
}

func BarionWebhook(ctx context.Context, db *mongo.Database, demo bool, id string) (bson.M, int) {
	id = strings.TrimSpace(id)
	if !barionID.MatchString(id) {
		return nil, 400
	}
	g, status := resolveGateway(ctx, db, demo, "barion", false)
	if status != 200 {
		return nil, status
	}
	result, status := g.barionAuthorization(ctx, id, "", "", nil)
	if status != 200 {
		return nil, status
	}
	key := "barion:" + id + ":" + result.Status + ":" + strings.ToLower(strings.TrimSpace(result.ProviderStatus))
	return applyWebhook(ctx, db, demo, "", result, key)
}

// Return only captured payments still requiring an event place. On redelivery
// a persisted capture can still have an unfinished booking or refund.
func applyWebhook(ctx context.Context, db *mongo.Database, demo bool, session string, result authorizationResult, eventID string) (bson.M, int) {
	transition, status := applyGatewayAuthorization(ctx, db, nil, session, result, eventID)
	if status != 200 {
		return nil, status
	}
	p := transition.payment
	if p["status"] != "captured" || p["fulfillmentStatus"] == "succeeded" {
		return nil, 200
	}
	if p["fulfillmentStatus"] == "failed" {
		return nil, refundFailedFulfillment(ctx, db, demo, p, "The captured payment could not be fulfilled.")
	}
	if p["fulfillmentKind"] == "client" {
		return nil, 200
	}
	return p, 200
}

func refundFailedFulfillment(ctx context.Context, db *mongo.Database, demo bool, p bson.M, reason string) int {
	_, status := approvePolicyRefund(ctx, db, demo, paymentID(p), "", paymentAmount(p, "amount"), text(p, "currency"), "fulfillment-compensation", reason)
	return status
}

// Only a definitive rejection can trigger compensation. A transport failure
// leaves fulfillment pending for redelivery, even after membership was saved.
func FinishWebhook(ctx context.Context, db *mongo.Database, demo bool, id string, accepted bool) int {
	p, status := paymentRecord(ctx, db, id)
	if status != 200 {
		return status
	}
	if p["status"] != "captured" || p["fulfillmentStatus"] == "succeeded" {
		return 200
	}
	if accepted {
		p["fulfillmentStatus"] = "succeeded"
		delete(p, "lastGatewayError")
		return persistPayment(ctx, db, p, true)
	}
	const reason = "The event place could not be fulfilled after payment authorization."
	p["fulfillmentStatus"], p["lastGatewayError"] = "failed", reason
	if status = persistPayment(ctx, db, p, true); status != 200 {
		return status
	}
	return refundFailedFulfillment(ctx, db, demo, p, reason)
}
