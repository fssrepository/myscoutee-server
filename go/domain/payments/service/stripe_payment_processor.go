package service

import (
	"context"
	"github.com/fssrepository/myscoutee-server/go/domain/events/dto"
	price "github.com/fssrepository/myscoutee-server/go/domain/payments/api"
	"math"
	"math/big"
	"net/url"
	"strconv"
	"strings"
)

// Match the API contract pinned by stripe-java 24.0.0.
const stripeVersion = "2023-10-16"

type stripeIntent struct {
	ID, Status, Currency string
	Amount               int64
	CancellationReason   string    `json:"cancellation_reason"`
	LastPaymentError     *struct{} `json:"last_payment_error"`
	NextAction           struct {
		Redirect struct{ URL string } `json:"redirect_to_url"`
	} `json:"next_action"`
}

func stripeMinor(amount float64, currency string) (string, bool) {
	digits, ok := price.CurrencyDigits(strings.ToUpper(strings.TrimSpace(currency)))
	if !ok {
		return "", false
	}
	decimal, ok := new(big.Rat).SetString(strconv.FormatFloat(amount, 'f', -1, 64))
	if !ok {
		return "", false
	}
	minor := decimal.Mul(decimal, big.NewRat(int64(math.Pow10(max(0, digits))), 1)).FloatString(0)
	_, err := strconv.ParseInt(minor, 10, 64)
	return minor, err == nil
}
func stripeMajor(amount int64, currency string) (float64, bool) {
	digits, ok := price.CurrencyDigits(strings.ToUpper(strings.TrimSpace(currency)))
	return float64(amount) / math.Pow10(max(0, digits)), ok
}
func (intent stripeIntent) authorization(checkoutID string) (authorizationResult, int) {
	amount, ok := stripeMajor(intent.Amount, intent.Currency)
	if !ok || intent.ID == "" {
		return authorizationResult{}, 502
	}
	status := "authorization_pending"
	switch strings.ToLower(strings.TrimSpace(intent.Status)) {
	case "requires_action":
		status = "customer_action_required"
	case "requires_capture":
		status = "authorized"
	case "succeeded":
		status = "captured"
	case "canceled":
		status = "released"
		if strings.EqualFold(strings.TrimSpace(intent.CancellationReason), "abandoned") {
			status = "expired"
		}
	case "requires_payment_method":
		if intent.LastPaymentError != nil {
			status = "failed"
		}
	}
	return authorizationResult{Provider: "stripe", CheckoutID: checkoutID, AuthorizationID: intent.ID, Status: status, Amount: amount, Currency: intent.Currency, ActionURL: intent.NextAction.Redirect.URL, ProviderStatus: intent.Status}, 200
}
func (g paymentGateway) stripe(ctx context.Context, path string, params url.Values, key string, result any) int {
	if g.provider != "stripe" {
		return 503
	}
	headers := map[string]string{"Authorization": "Bearer " + g.credential, "Stripe-Version": stripeVersion}
	method := "GET"
	if params != nil {
		key = strings.TrimSpace(key)
		if key == "" {
			return 400
		}
		method = "POST"
		headers["Content-Type"] = "application/x-www-form-urlencoded"
		headers["Idempotency-Key"] = key
	}
	return g.request(ctx, method, "/v1/"+path, params.Encode(), headers, result)
}
func (g paymentGateway) stripePrepare(ctx context.Context, req *dto.CheckoutRequest, session, reference string) (authorizationResult, int) {
	session, reference = strings.TrimSpace(session), strings.TrimSpace(reference)
	if session == "" || g.publicURL == "" {
		return authorizationResult{}, 400
	}
	values := url.Values{}
	for k, v := range map[string]string{"checkout_session_id": session, "source_id": req.SourceID, "user_id": req.UserID} {
		values.Set("metadata["+k+"]", v)
		if reference == "" {
			values.Set("payment_intent_data[metadata]["+k+"]", v)
		}
	}
	success := g.publicURL + "/game?payment=success&session_id="
	if reference != "" {
		amount, ok := stripeMinor(req.TotalAmount, req.Currency)
		if !ok {
			return authorizationResult{}, 400
		}
		values.Set("amount", amount)
		values.Set("currency", strings.ToLower(req.Currency))
		values.Set("payment_method", reference)
		values.Set("payment_method_types[0]", "card")
		values.Set("confirm", "true")
		values.Set("return_url", success+session)
		var intent stripeIntent
		if status := g.stripe(ctx, "payment_intents", values, "myscoutee:authorization:"+session, &intent); status != 200 {
			return authorizationResult{}, status
		}
		return intent.authorization(intent.ID)
	}
	values.Set("mode", "payment")
	values.Set("success_url", success+"{CHECKOUT_SESSION_ID}")
	values.Set("cancel_url", g.publicURL+"/game?payment=cancel")
	values.Set("client_reference_id", session)
	values.Set("payment_intent_data[setup_future_usage]", "off_session")
	for i, item := range req.LineItems {
		amount, ok := stripeMinor(item.Amount, item.Currency)
		if !ok {
			return authorizationResult{}, 400
		}
		key := "line_items[" + strconv.Itoa(i) + "]"
		values.Set(key+"[quantity]", "1")
		values.Set(key+"[price_data][currency]", strings.ToLower(item.Currency))
		values.Set(key+"[price_data][unit_amount]", amount)
		values.Set(key+"[price_data][product_data][name]", item.Label)
		if item.Detail != "" {
			values.Set(key+"[price_data][product_data][description]", item.Detail)
		}
	}
	var s struct {
		ID, URL, Status string
		Intent          string `json:"payment_intent"`
	}
	if status := g.stripe(ctx, "checkout/sessions", values, "myscoutee:checkout:"+session, &s); status != 200 {
		return authorizationResult{}, status
	}
	if s.ID == "" || s.URL == "" {
		return authorizationResult{}, 502
	}
	return authorizationResult{Provider: "stripe", CheckoutID: s.ID, AuthorizationID: s.Intent, Status: "customer_action_required", Amount: req.TotalAmount, Currency: req.Currency, ActionURL: s.URL, ProviderStatus: s.Status}, 200
}
func stripeResource(id string) bool {
	return id != "" && id != "." && id != ".." && url.PathEscape(id) == id
}
func (g paymentGateway) stripeIntent(ctx context.Context, checkout, id, operation, key string, amount *float64) (authorizationResult, int) {
	id = strings.TrimSpace(id)
	if !stripeResource(id) {
		return authorizationResult{}, 400
	}
	path := "payment_intents/" + id
	var intent stripeIntent
	if status := g.stripe(ctx, path, nil, "", &intent); status != 200 {
		return authorizationResult{}, status
	}
	if intent.ID != id {
		return authorizationResult{}, 502
	}
	if operation == "" {
		return intent.authorization(checkout)
	}
	values := url.Values{}
	switch operation {
	case "capture":
		if amount != nil {
			v, ok := stripeMinor(*amount, intent.Currency)
			if !ok {
				return authorizationResult{}, 400
			}
			values.Set("amount_to_capture", v)
		}
	case "cancel":
		values.Set("cancellation_reason", "requested_by_customer")
	default:
		return authorizationResult{}, 400
	}
	var updated stripeIntent
	if status := g.stripe(ctx, path+"/"+operation, values, key, &updated); status != 200 {
		return authorizationResult{}, status
	}
	if updated.ID != id {
		return authorizationResult{}, 502
	}
	return updated.authorization("")
}
func (g paymentGateway) stripeRefund(ctx context.Context, id, refundID string, amount float64, currency, key string) (refundResult, int) {
	var values url.Values
	path := "refunds"
	if refundID == "" {
		v, ok := stripeMinor(amount, currency)
		if !ok || amount <= 0 || !stripeResource(id) {
			return refundResult{}, 400
		}
		values = url.Values{"payment_intent": {id}, "amount": {v}, "reason": {"requested_by_customer"}}
	} else {
		if !stripeResource(refundID) {
			return refundResult{}, 400
		}
		path += "/" + refundID
	}
	var result struct {
		ID, Status, Currency string
		Amount               int64
		Intent               string `json:"payment_intent"`
	}
	if status := g.stripe(ctx, path, values, key, &result); status != 200 {
		return refundResult{}, status
	}
	n, ok := stripeMajor(result.Amount, result.Currency)
	if !ok || result.ID == "" || result.Intent == "" || refundID != "" && refundID != result.ID || id != "" && result.Intent != id {
		return refundResult{}, 502
	}
	providerStatus := strings.ToLower(strings.TrimSpace(result.Status))
	state := "pending"
	switch providerStatus {
	case "succeeded":
		state = "succeeded"
	case "failed", "canceled":
		state = "failed"
	}
	return refundResult{Provider: "stripe", AuthorizationID: result.Intent, RefundID: result.ID, Status: state, Amount: n, Currency: result.Currency, ProviderStatus: providerStatus}, 200
}
