package service

import (
	"context"
	"encoding/json"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"github.com/fssrepository/myscoutee-server/go/domain/events/dto"
	"math"
	"regexp"
	"strconv"
	"strings"
)

var barionID = regexp.MustCompile("^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[1-5][0-9a-fA-F]{3}-[89aAbB][0-9a-fA-F]{3}-[0-9a-fA-F]{12}$")

type barionTransaction struct {
	TransactionID, TransactionType, Status string
	Total                                  json.Number
}
type barionResponse struct {
	PaymentID, Status, Currency, GatewayURL, DelayedCaptureUntil string
	IsSuccessful                                                 bool
	Total                                                        json.Number
	Transactions, RefundedTransactions                           []barionTransaction
	Errors                                                       []json.RawMessage
}

func (g paymentGateway) barionPost(ctx context.Context, operation string, payload map[string]any, key string) (barionResponse, int) {
	if g.provider != "barion" {
		return barionResponse{}, 503
	}
	payload["POSKey"] = g.credential
	body, err := json.Marshal(payload)
	if err != nil {
		return barionResponse{}, 400
	}
	headers := map[string]string{"Content-Type": "application/json"}
	if key != "" {
		headers["Idempotency-Key"] = key
	}
	var resp barionResponse
	status := g.request(ctx, "POST", "/v2/Payment/"+operation, string(body), headers, &resp)
	if len(resp.Errors) > 0 {
		return barionResponse{}, 502
	}
	return resp, status
}
func (g paymentGateway) barionPrepare(ctx context.Context, req *dto.CheckoutRequest, session, reference string) (authorizationResult, int) {
	session, reference = strings.TrimSpace(session), strings.TrimSpace(reference)
	if session == "" || g.publicURL == "" || g.merchant == "" {
		return authorizationResult{}, 400
	}
	items := make([]map[string]any, 0, len(req.LineItems))
	for _, line := range req.LineItems {
		description := line.Detail
		if strings.TrimSpace(description) == "" {
			description = line.Label
		}
		items = append(items, map[string]any{"Name": line.Label, "Description": description, "Quantity": 1, "Unit": "pcs", "UnitPrice": line.Amount, "ItemTotal": line.Amount})
	}
	id := "myscoutee:" + session
	payload := map[string]any{"PaymentType": "Immediate", "GuestCheckOut": true, "FundingSources": []string{"BankCard"}, "PaymentRequestId": id, "Locale": "en-US", "Currency": strings.ToUpper(req.Currency),
		"Transactions": []map[string]any{{"POSTransactionId": id + ":0", "Payee": g.merchant, "Total": req.TotalAmount, "Items": items}},
		"RedirectUrl":  g.publicURL + "/game?payment=success", "CallbackUrl": g.publicURL + "/api/payment/webhooks/barion"}
	if reference != "" {
		payload["RecurrenceType"] = "OneClickPayment"
		payload["TraceId"] = reference
	}
	resp, status := g.barionPost(ctx, "Start", payload, "")
	if status != 200 {
		return authorizationResult{}, status
	}
	if !barionID.MatchString(resp.PaymentID) {
		return authorizationResult{}, 502
	}
	state := "customer_action_required"
	switch strings.ToLower(resp.Status) {
	case "succeeded":
		state = "captured"
	case "authorized":
		state = "authorized"
	case "failed", "canceled":
		state = "failed"
	default:
		if strings.TrimSpace(resp.GatewayURL) == "" {
			return authorizationResult{}, 502
		}
	}
	return authorizationResult{Provider: "barion", CheckoutID: resp.PaymentID, AuthorizationID: resp.PaymentID, Status: state, Amount: req.TotalAmount, Currency: req.Currency, ActionURL: resp.GatewayURL, ProviderStatus: resp.Status}, 200
}
func (g paymentGateway) barionState(ctx context.Context, id string) (barionResponse, int) {
	if g.provider != "barion" || !barionID.MatchString(id) {
		return barionResponse{}, 400
	}
	var resp barionResponse
	status := g.request(ctx, "GET", "/v4/payment/"+id+"/paymentstate", "", map[string]string{"x-pos-key": g.credential}, &resp)
	if len(resp.Errors) > 0 || resp.PaymentID != "" && !strings.EqualFold(resp.PaymentID, id) {
		return barionResponse{}, 502
	}
	return resp, status
}
func (b barionResponse) authorization(id string) authorizationResult {
	state := "authorization_pending"
	switch strings.ToLower(b.Status) {
	case "prepared", "started", "inprogress":
		state = "customer_action_required"
	case "authorized":
		state = "authorized"
	case "succeeded":
		reversed := len(b.Transactions) > 0
		for _, t := range b.Transactions {
			reversed = reversed && strings.EqualFold(t.Status, "reversed")
		}
		if reversed {
			state = "released"
		} else {
			state = "captured"
		}
	case "expired":
		state = "expired"
	case "canceled", "failed":
		state = "failed"
	}
	amount, _ := b.Total.Float64()
	return authorizationResult{Provider: "barion", CheckoutID: id, AuthorizationID: id, Status: state, Amount: amount, Currency: b.Currency, ActionURL: b.GatewayURL, CaptureBeforeISO: b.DelayedCaptureUntil, ProviderStatus: b.Status}
}

// Use integer units for allocation across transactions, including four-decimal currencies.
func barionUnits(n float64) (int64, bool) {
	units := math.Round(n * 10000)
	return int64(units), units >= 0 && units <= 1<<53 && units/10000 == n
}
func barionAllocation(source []barionTransaction, total float64, refundKey string) ([]map[string]any, int) {
	remaining, ok := barionUnits(total)
	if !ok {
		return nil, 400
	}
	items := []map[string]any{}
	index := 0
	for _, tx := range source {
		if refundKey != "" {
			if remaining == 0 {
				break
			}
			switch strings.ToLower(tx.TransactionType) {
			case "cardpayment", "shop", "banktransferpayment":
			default:
				continue
			}
		}
		i := index
		index++
		amount, err := tx.Total.Float64()
		units, ok := barionUnits(amount)
		if err != nil || !ok {
			return nil, 502
		}
		part := min(remaining, units)
		if part == 0 && refundKey != "" {
			continue
		}
		if strings.TrimSpace(tx.TransactionID) == "" {
			return nil, 502
		}
		item := map[string]any{"TransactionId": tx.TransactionID}
		if refundKey == "" {
			item["Total"] = float64(part) / 10000
		} else {
			item["POSTransactionId"] = "myscoutee-refund-" + refundKey + "-" + strconv.Itoa(i)
			item["AmountToRefund"] = float64(part) / 10000
			item["Comment"] = "MyScoutee approved refund"
		}
		items = append(items, item)
		remaining -= part
	}
	if remaining != 0 || len(items) == 0 {
		return nil, 400
	}
	return items, 200
}
func (g paymentGateway) barionAuthorization(ctx context.Context, id, operation, key string, amount *float64) (authorizationResult, int) {
	state, status := g.barionState(ctx, id)
	if status != 200 {
		return authorizationResult{}, status
	}
	current := state.authorization(id)
	if operation == "" {
		return current, 200
	}
	if strings.TrimSpace(key) == "" {
		return authorizationResult{}, 400
	}
	if operation == "capture" && current.Status == "captured" || operation == "cancel" && current.Status == "released" {
		return current, 200
	}
	if current.Status != "authorized" {
		return authorizationResult{}, 409
	}
	payload := map[string]any{"PaymentId": id}
	action := "CancelAuthorization"
	if operation == "capture" {
		action = "Capture"
		target := current.Amount
		if amount != nil {
			target = *amount
		}
		if target < 0 || target > current.Amount {
			return authorizationResult{}, 400
		}
		entries, status := barionAllocation(state.Transactions, target, "")
		if status != 200 {
			return authorizationResult{}, status
		}
		payload["Transactions"] = entries
	} else if operation != "cancel" {
		return authorizationResult{}, 400
	}
	response, status := g.barionPost(ctx, action, payload, "")
	if status != 200 {
		return authorizationResult{}, status
	}
	if !response.IsSuccessful {
		return authorizationResult{}, 502
	}
	latest, status := g.barionState(ctx, id)
	if status != 200 {
		return authorizationResult{}, status
	}
	return latest.authorization(id), 200
}
func (g paymentGateway) barionRefund(ctx context.Context, id string, amount float64, currency, key string) (refundResult, int) {
	if amount <= 0 || strings.TrimSpace(key) == "" {
		return refundResult{}, 400
	}
	state, status := g.barionState(ctx, id)
	if status != 200 {
		return refundResult{}, status
	}
	if !strings.EqualFold(state.Status, "succeeded") {
		return refundResult{}, 409
	}
	guid := util.NameUUID(strings.TrimSpace(key))
	entries, status := barionAllocation(state.Transactions, amount, guid)
	if status != 200 {
		return refundResult{}, status
	}
	resp, status := g.barionPost(ctx, "Refund", map[string]any{"PaymentId": id, "TransactionsToRefund": entries}, guid)
	if status != 200 {
		return refundResult{}, status
	}
	success := len(resp.RefundedTransactions) > 0
	total := int64(0)
	for _, tx := range resp.RefundedTransactions {
		n, err := tx.Total.Float64()
		units, ok := barionUnits(n)
		if err != nil || !ok || units > (1<<53)-total {
			return refundResult{}, 502
		}
		total += units
		success = success && strings.EqualFold(tx.Status, "succeeded")
	}
	result := "Failed"
	if success {
		result = "Succeeded"
	}
	currency = strings.ToUpper(strings.TrimSpace(currency))
	if currency == "" {
		currency = state.Currency
	}
	return refundResult{Provider: "barion", AuthorizationID: id, RefundID: guid, Status: strings.ToLower(result), Amount: float64(total) / 10000, Currency: currency, ProviderStatus: result}, 200
}
