package service

import (
	"cmp"
	"context"
	events "github.com/fssrepository/myscoutee-server/go/domain/events/service"
	"maps"
	"math"
	"strconv"
	"strings"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	notify "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/api"
	price "github.com/fssrepository/myscoutee-server/go/domain/payments/api"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

func paymentRecord(ctx context.Context, db *mongo.Database, id string) (bson.M, int) {
	id = strings.TrimSpace(id)
	if id == "" {
		return nil, 400
	}
	row, err := store.One[bson.M](db.Collection("payments").FindOne(ctx, bson.M{"_id": store.MongoID(id)}))
	if err != nil {
		return nil, 503
	}
	if row == nil {
		return nil, 404
	}
	return *row, 200
}
func refundTarget(target float64) string { return strconv.FormatInt(int64(math.Round(target*100)), 10) }
func refundHistoryID(payment bson.M, total float64) string {
	id := "refund:" + paymentID(payment)
	if paymentAmount(payment, "refundedAmount") > 0 {
		id += ":" + refundTarget(total)
	}
	return id
}

func refundHistoryFields(row, payment bson.M) {
	for _, key := range []string{"userId", "recipientUserId", "sourceId", "paymentMethodId", "provider", "receiptPayerName", "receiptRecipientName", "receiptNote", "fulfillmentKind", "fulfillmentStatus", "contextEventId", "contextSubEventId", "bookingStatus", "bookingStartAtIso", "bookingEndAtIso", "cancellationPolicy"} {
		if v := payment[key]; v != nil {
			row[key] = v
		} else {
			delete(row, key)
		}
	}
	row["auditKind"], row["supersedesPaymentId"] = "refund", paymentID(payment)
}
func saveRefundHistory(ctx context.Context, db *mongo.Database, payment bson.M) (bson.M, int) {
	amount := paymentAmount(payment, "refundedAmount")
	at := text(payment, "refundedAtIso")
	if amount <= 0 || at == "" || paymentID(payment) == "" {
		return nil, 200
	}
	id := "refund:" + paymentID(payment)
	delta, target := paymentAmount(payment, "gatewayRefundAmount"), paymentAmount(payment, "gatewayRefundTargetAmount")
	if text(payment, "gatewayRefundOperationKey") != "" && delta > 0 && target == amount {
		if target > delta {
			id += ":" + refundTarget(target)
		}
		amount = delta
	}
	history, status := paymentRecord(ctx, db, id)
	if status != 200 && status != 404 {
		return nil, status
	}
	existing := history != nil
	if !existing {
		history = bson.M{"_id": id}
	}
	if history["status"] == "refunded" && paymentAmount(history, "amount") == amount {
		return history, 200
	}
	pending := history["refundRequestStatus"] == "pending"
	previous := paymentAmount(history, "accountedSpentAmount")
	refundHistoryFields(history, payment)
	for _, key := range []string{"gatewayRefundId", "gatewayRefundStatus", "gatewayRefundOperationKey", "gatewayRefundAmount", "gatewayRefundTargetAmount", "refundStatus", "refundRuleId", "refundNote", "refundRequestStatus", "refundRequestedAtIso", "refundRequestedByUserId", "refundReviewedAtIso", "refundReviewedByUserId"} {
		if v := payment[key]; v != nil {
			history[key] = v
		}
	}
	currency := cmp.Or(text(payment, "refundCurrency"), text(payment, "currency"), "USD")
	history["currency"], history["refundCurrency"] = currency, currency
	history["status"], history["amount"], history["refundedAmount"] = "refunded", amount, amount
	history["refundedAtIso"], history["accountedSpentAmount"] = at, amount
	if text(history, "createdDate") == "" {
		history["createdDate"] = at
	}
	if pending {
		history["refundRequestStatus"] = "approved"
	}
	if status := persistPayment(ctx, db, history, existing); status != 200 {
		return nil, status
	}
	recipient := text(history, "recipientUserId")
	if pending && recipient != "" {
		_, err := db.Collection("users").UpdateOne(ctx, bson.M{"userId": recipient, "paymentRefundsPending": bson.M{"$gt": 0}}, bson.M{"$inc": bson.M{"paymentRefundsPending": -1}})
		if err != nil {
			return nil, 503
		}
	}
	return history, projectPaymentDelta(ctx, db, recipient, text(history, "userId"), strings.ToUpper(currency), amount-previous)
}

func captureRefundReceipt(ctx context.Context, db *mongo.Database, demo bool, intent bson.M) int {
	if text(intent, "gatewayRefundStatus") == "succeeded" {
		return 200
	}
	id, provider := paymentID(intent), text(intent, "provider")
	amount := paymentAmount(intent, "gatewayRefundAmount")
	authorization, currency, key := text(intent, "gatewayAuthorizationId"), text(intent, "currency"), text(intent, "gatewayRefundOperationKey")
	if amount <= 0 || authorization == "" || key == "" {
		return 409
	}
	g, status := resolveGateway(ctx, db, demo, provider, false)
	if status != 200 {
		return status
	}
	lookup := ""
	if intent["gatewayRefundStatus"] == "pending" {
		lookup = text(intent, "gatewayRefundId")
	}
	var result refundResult
	switch provider {
	case "stripe":
		result, status = g.stripeRefund(ctx, authorization, lookup, amount, currency, key)
	case "barion":
		if lookup != "" {
			return 503
		}
		result, status = g.barionRefund(ctx, authorization, amount, currency, key)
	default:
		return 503
	}
	if status != 200 {
		return status
	}
	if result.Provider != provider || result.AuthorizationID != authorization || result.Amount != amount || !strings.EqualFold(result.Currency, currency) {
		return 409
	}
	for range 3 {
		current, status := paymentRecord(ctx, db, id)
		if status != 200 {
			return status
		}
		if text(current, "gatewayRefundOperationKey") != key {
			if result.Status == "succeeded" && paymentAmount(current, "refundedAmount") >= paymentAmount(intent, "gatewayRefundTargetAmount") {
				return 200
			}
			return 409
		}
		current["gatewayRefundId"], current["gatewayRefundStatus"] = result.RefundID, result.Status
		if result.Status == "succeeded" {
			delete(current, "lastGatewayError")
		} else {
			current["lastGatewayError"] = result.ProviderStatus
		}
		if status = persistPayment(ctx, db, current, true); status == 409 {
			continue
		} else if status != 200 {
			return status
		}
		switch result.Status {
		case "succeeded":
			return 200
		case "pending":
			return 503
		default:
			return 502
		}
	}
	return 409
}
func setRefundAmount(row bson.M, amount float64, currency, at string) {
	row["refundStatus"] = "partial"
	if amount >= paymentAmount(row, "amount") {
		row["refundStatus"] = "full"
	}
	row["refundedAmount"], row["refundCurrency"], row["refundedAtIso"] = amount, currency, at
}
func finishCapturedRefund(ctx context.Context, db *mongo.Database, user bson.M, demo bool, intent bson.M, at string) (bson.M, int) {
	target := paymentAmount(intent, "gatewayRefundTargetAmount")
	if status := captureRefundReceipt(ctx, db, demo, intent); status != 200 {
		return nil, status
	}
	for range 3 {
		current, status := paymentRecord(ctx, db, paymentID(intent))
		if status != 200 {
			return nil, status
		}
		if paymentAmount(current, "refundedAmount") >= target {
			return current, 200
		}
		setRefundAmount(current, target, text(current, "currency"), at)
		if status = savePayment(ctx, db, user, current, true); status == 409 {
			continue
		} else if status != 200 {
			return nil, status
		}
		_, status = saveRefundHistory(ctx, db, current)
		return current, status
	}
	return nil, 409
}
func planRefund(row bson.M, amount float64) {
	row["gatewayRefundOperationKey"] = "refund-request:" + paymentID(row) + ":" + refundTarget(amount)
	row["gatewayRefundAmount"] = price.RoundMoney(amount - paymentAmount(row, "refundedAmount"))
	row["gatewayRefundTargetAmount"] = amount
}
func settleAuthorization(ctx context.Context, db *mongo.Database, user, current bson.M, demo bool, amount float64, operation string) (bson.M, int) {
	authID, provider := text(current, "gatewayAuthorizationId"), text(current, "provider")
	g, code := resolveGateway(ctx, db, demo, provider, false)
	if code != 200 {
		return nil, code
	}
	key := operation + ":" + paymentID(current)
	action := "cancel"
	var capture *float64
	if paid := paymentAmount(current, "amount"); amount < paid {
		action = "capture"
		capture = new(price.RoundMoney(paid - amount))
	}
	var result authorizationResult
	if provider == "stripe" {
		result, code = g.stripeIntent(ctx, "", authID, action, key, capture)
	} else {
		result, code = g.barionAuthorization(ctx, authID, action, key, capture)
	}
	if code != 200 {
		return nil, code
	}
	transition, code := applyGatewayAuthorization(ctx, db, user, text(current, "checkoutSessionId"), result, "operation:"+key)
	return transition.payment, code
}
func approvePolicyRefund(ctx context.Context, db *mongo.Database, demo bool, id, at string, requested float64, currency, rule, note string) (bson.M, int) {
	current, status := paymentRecord(ctx, db, id)
	if status != 200 {
		return nil, status
	}
	paid := paymentAmount(current, "amount")
	amount := price.RoundMoney(min(paid, requested))
	if amount <= 0 {
		return nil, 409
	}
	at = cmp.Or(at, util.ISO(time.Now()))
	rule = cmp.Or(rule, "owner-approved-request")
	note = cmp.Or(note, "Refund approved by the payment recipient.")
	currency = cmp.Or(currency, text(current, "currency"), "USD")
	user, err := paymentProfile(ctx, db, current)
	if err != nil {
		return nil, 503
	}
	refunded := paymentAmount(current, "refundedAmount")
	if refunded > 0 && paymentAmount(current, "gatewayRefundTargetAmount") <= refunded {
		if _, status = saveRefundHistory(ctx, db, current); status != 200 {
			return nil, status
		}
	}
	if text(current, "gatewayRefundOperationKey") != "" && paymentAmount(current, "gatewayRefundTargetAmount") > refunded {
		current, status = finishCapturedRefund(ctx, db, user, demo, current, at)
		if status != 200 {
			return nil, status
		}
	}
	if amount <= paymentAmount(current, "refundedAmount") {
		_, status = saveRefundHistory(ctx, db, current)
		return current, status
	}
	authID, provider := text(current, "gatewayAuthorizationId"), text(current, "provider")
	if authID != "" && provider != "cash" && provider != "bank-transfer" && provider != "dummy" {
		switch text(current, "status") {
		case "authorized":
			if _, status = settleAuthorization(ctx, db, user, current, demo, amount, "refund-request"); status != 200 {
				return nil, status
			}
		case "captured", "partially_refunded", "refunded":
			planRefund(current, amount)
			delete(current, "gatewayRefundId")
			current["gatewayRefundStatus"] = "requested"
			current["refundRuleId"], current["refundNote"] = rule, note
			if status = persistPayment(ctx, db, current, true); status != 200 {
				return nil, status
			}
			return finishCapturedRefund(ctx, db, user, demo, current, at)
		}
	}
	current, status = paymentRecord(ctx, db, id)
	if status != 200 {
		return nil, status
	}
	amount = max(amount, paymentAmount(current, "refundedAmount"))
	if paymentAmount(current, "gatewayRefundTargetAmount") != amount {
		planRefund(current, amount)
	}
	setRefundAmount(current, amount, currency, at)
	current["refundRuleId"], current["refundNote"] = rule, note
	if status = savePayment(ctx, db, user, current, true); status != 200 {
		return nil, status
	}
	_, status = saveRefundHistory(ctx, db, current)
	return current, status
}

const changedTermsRule = "event-terms-changed"
const changedTermsNote = "Changed event terms: full remaining refund."

func RequestRefund(ctx context.Context, db *mongo.Database, outbox notify.NotificationDelivery, actor, id string, changedTerms bool) (bson.M, int) {
	if actor == "" {
		return nil, 400
	}
	lock := cardLock(id)
	lock.Lock()
	defer lock.Unlock()
	payment, status := paymentRecord(ctx, db, id)
	if status != 200 {
		return nil, status
	}
	if text(payment, "userId") != actor {
		return nil, 403
	}
	recipient := text(payment, "recipientUserId")
	audit := text(payment, "auditKind")
	if recipient == "" || recipient == actor || !refundable(payment) || audit != "" && audit != "payment" || changedTerms && payment["eventChangeRefundEligible"] != true {
		return nil, 409
	}
	total := paymentAmount(payment, "amount")
	remaining := max(0, total-paymentAmount(payment, "refundedAmount"))
	historyID := "refund:" + paymentID(payment)
	if changedTerms {
		historyID = refundHistoryID(payment, total)
	}
	history, status := paymentRecord(ctx, db, historyID)
	if status != 404 && status != 200 {
		return nil, status
	}
	if history != nil {
		state := strings.ToLower(text(history, "refundRequestStatus"))
		if state != "pending" && state != "approved" {
			return nil, 409
		}
		if changedTerms && state == "pending" && history["refundRuleId"] != changedTermsRule {
			history["amount"], history["refundedAmount"], history["gatewayRefundTargetAmount"] = remaining, remaining, total
			history["refundRuleId"], history["refundNote"] = changedTermsRule, changedTermsNote
			if status = persistPayment(ctx, db, history, true); status != 200 {
				return nil, status
			}
		}
		return historyMutation(ctx, db, actor, history)
	}
	now := util.ISO(time.Now())
	amount, target, currency, rule, note := remaining, total, text(payment, "currency"), new(changedTermsRule), changedTermsNote
	if !changedTerms {
		preview, err := historyPreview(payment, false)
		if err != nil {
			return nil, 503
		}
		amount, target, currency, rule, note = preview.RefundableAmount, preview.RefundableAmount, preview.Currency, preview.RuleID, preview.RuleDescription
	}
	if amount <= 0 {
		return nil, 409
	}
	history = bson.M{"_id": historyID, "status": "refund_requested", "amount": amount, "currency": currency,
		"gatewayRefundTargetAmount": target, "refundedAmount": amount, "refundCurrency": currency,
		"refundRuleId": rule, "refundNote": note, "refundRequestStatus": "pending", "refundRequestedAtIso": now,
		"refundRequestedByUserId": actor, "accountedSpentAmount": 0.0, "createdDate": now}
	if rule != nil {
		history["refundRuleId"] = *rule
	}
	refundHistoryFields(history, payment)
	if status = persistPayment(ctx, db, history, false); status != 200 {
		return nil, status
	}
	if _, err := db.Collection("users").UpdateOne(ctx, bson.M{"userId": recipient}, bson.M{"$inc": bson.M{"paymentRefundsPending": 1}}); err != nil {
		return nil, 503
	}
	if err := notifyRefund(ctx, db, outbox, history, actor, recipient, false); err != nil {
		return nil, 503
	}
	return historyMutation(ctx, db, actor, history)
}

func completeEventCancellation(ctx context.Context, db *mongo.Database, demo bool, payment bson.M, reason string) (bson.M, int) {
	refunded, status := approvePolicyRefund(ctx, db, demo, paymentID(payment), "", paymentAmount(payment, "amount"), text(payment, "currency"), reason, "Event booking cancelled; full remaining amount returned.")
	if status != 200 {
		return nil, status
	}
	if refunded["bookingStatus"] != "cancelled" || refunded["refundRequestedTargetAmount"] != nil || refunded["eventChangeRefundEligible"] == true {
		refunded["bookingStatus"], refunded["cancelledAtIso"], refunded["eventChangeRefundEligible"] = "cancelled", util.ISO(time.Now()), false
		status = persistPayment(ctx, db, refunded, true)
	}
	return refunded, status
}

func ApproveRefund(ctx context.Context, db *mongo.Database, outbox notify.NotificationDelivery, actor, id string, demo bool) (bson.M, int) {
	if actor == "" {
		return nil, 400
	}
	selected, status := paymentRecord(ctx, db, id)
	if status != 200 {
		return nil, status
	}
	primary := paymentID(selected)
	historyID := "refund:" + primary
	if text(selected, "auditKind") == "refund" {
		historyID, primary = primary, text(selected, "supersedesPaymentId")
	}
	lock := cardLock(primary)
	lock.Lock()
	defer lock.Unlock()
	payment, status := paymentRecord(ctx, db, primary)
	if status != 200 {
		return nil, status
	}
	if text(payment, "recipientUserId") != actor {
		return nil, 403
	}
	request, status := paymentRecord(ctx, db, historyID)
	if status == 404 {
		return nil, 409
	}
	if status != 200 {
		return nil, status
	}
	switch strings.ToLower(text(request, "refundRequestStatus")) {
	case "approved":
		return historyMutation(ctx, db, actor, request)
	case "pending":
	default:
		return nil, 409
	}
	now := util.ISO(time.Now())
	rule := text(request, "refundRuleId")
	if rule == changedTermsRule {
		payment, status = completeEventCancellation(ctx, db, demo, payment, rule)
	} else {
		payment, status = approvePolicyRefund(ctx, db, demo, primary, now, paymentAmount(request, "refundedAmount"), text(request, "refundCurrency"), rule, text(request, "refundNote"))
	}
	if status != 200 {
		return nil, status
	}
	history, status := saveRefundHistory(ctx, db, payment)
	if status != 200 {
		return nil, status
	}
	if history == nil {
		return nil, 409
	}
	history["refundRequestStatus"], history["refundReviewedByUserId"], history["refundReviewedAtIso"] = "approved", actor, now
	if status = persistPayment(ctx, db, history, true); status != 200 {
		return nil, status
	}
	if err := notifyRefund(ctx, db, outbox, history, actor, text(payment, "userId"), true); err != nil {
		return nil, 503
	}
	return historyMutation(ctx, db, actor, history)
}

func notifyRefund(ctx context.Context, db *mongo.Database, outbox notify.NotificationDelivery, row bson.M, actor, recipient string, approved bool) error {
	id, source := text(row, "supersedesPaymentId"), text(row, "sourceId")
	kind, title, body := "payment-refund-requested", "Refund requested", "A payer requested a refund for "+source+"."
	if approved {
		kind, title, body = "payment-refund-approved", "Refund approved", "The payment recipient approved your refund request."
	}
	payload := map[string]string{"paymentId": id, "sourceId": source, "refundRequestStatus": text(row, "refundRequestStatus"),
		"refundAmount": price.PriceNumber(paymentAmount(row, "refundedAmount")), "refundCurrency": text(row, "refundCurrency"), "refundRuleId": text(row, "refundRuleId"),
		"notification_title_key": "notification.kind." + kind + ".title", "notification_message_key": "notification.kind." + kind + ".message"}
	profile, err := store.One[bson.M](db.Collection("users").FindOne(ctx, bson.M{"userId": recipient}, options.FindOne().SetProjection(bson.M{"workspaceGroupId": 1})))
	if err != nil {
		return err
	}
	if profile != nil && text(*profile, "workspaceGroupId") != "" {
		payload["workspaceGroupId"] = text(*profile, "workspaceGroupId")
	}
	_, err = outbox.Enqueue(ctx, notify.NotificationIntent{Type: kind, EntityType: "payment", EntityID: id, RecipientScope: "payment-participant", RecipientUserIDs: []string{recipient}, Title: title, Body: body, ClickURL: "/game?payments=1", IconURL: "/assets/logo/heart.webp", BadgeURL: "/assets/logo/heart.webp", Tag: kind + "-" + id, Payload: payload, CreatedUser: actor})
	return err
}

func cancelBooking(ctx context.Context, db *mongo.Database, user, payment bson.M, start string, policy any, demo bool) int {
	if payment == nil || payment["bookingStatus"] == "cancelled" || payment["refundStatus"] == "full" {
		return 200
	}
	now := util.ISO(time.Now())
	provider := text(payment, "provider")
	online := provider != "dummy" && provider != "cash" && provider != "bank-transfer"
	if payment["status"] == "authorized" && online && text(payment, "gatewayAuthorizationId") != "" {
		var code int
		payment, code = settleAuthorization(ctx, db, user, payment, demo, paymentAmount(payment, "amount"), "cancel-booking")
		if code != 200 {
			return code
		}
		if payment["status"] != "released" {
			return 502
		}
	}
	if payment["status"] == "authorized" || payment["status"] == "released" {
		payment["bookingStatus"], payment["cancelledAtIso"] = "cancelled", now
		payment["refundStatus"], payment["refundedAmount"], payment["refundedAtIso"], payment["refundRuleId"], payment["refundNote"] = "none", nil, nil, nil, nil
		if payment["status"] == "authorized" {
			payment["refundNote"] = "Authorization release pending."
		}
		return savePayment(ctx, db, user, payment, true)
	}
	input := maps.Clone(payment)
	delete(input, "fulfillmentKind")
	if text(input, "bookingStartAtIso") == "" {
		input["bookingStartAtIso"] = start
	}
	if input["cancellationPolicy"] == nil {
		input["cancellationPolicy"] = policy
	}
	preview, err := historyPreview(input, false)
	if err != nil {
		return 503
	}
	amount := price.RoundMoney(preview.RefundableAmount)
	if preview.PaidAmount > 0 {
		preview.setRefund(amount)
	}
	note := "This cancellation falls outside the configured reimbursement windows."
	if preview.PaidAmount <= 0 {
		note = "This booking did not charge a paid amount."
	} else if preview.RefundKind != nil {
		window := strconv.Itoa(int(*preview.RuleOffsetValue)) + " " + *preview.RuleOffsetUnit
		value := price.PriceNumber(refundAmount(preview.RefundValue))
		switch *preview.RefundKind {
		case "full":
			note = "Full refund when cancelled at least " + window + " before start."
		case "none":
			note = "No refund within the " + window + " cancellation window."
		case "fixed_amount":
			note = "Refund " + value + " when cancelled at least " + window + " before start."
		default:
			note = "Refund " + value + "% when cancelled at least " + window + " before start."
		}
	} else if preview.noPolicy {
		note = "No cancellation reimbursement policy was active for this booking."
	}
	target := max(amount, paymentAmount(payment, "gatewayRefundTargetAmount"))
	if target > 0 {
		if online && (payment["status"] == "captured" || payment["status"] == "partially_refunded") && text(payment, "gatewayAuthorizationId") == "" {
			return 409
		}
		var code int
		rule := ""
		if preview.RuleID != nil {
			rule = *preview.RuleID
		}
		payment, code = approvePolicyRefund(ctx, db, demo, paymentID(payment), now, target, preview.Currency, rule, note)
		if code != 200 {
			return code
		}
	} else if paymentAmount(payment, "refundedAmount") == 0 {
		payment["refundedAmount"], payment["refundCurrency"], payment["refundRuleId"], payment["refundNote"], payment["refundStatus"] = amount, preview.Currency, preview.RuleID, note, preview.Status
	}
	payment["bookingStatus"], payment["cancelledAtIso"] = "cancelled", now
	return savePayment(ctx, db, user, payment, true)
}
func CancelEventBooking(ctx context.Context, db *mongo.Database, user, event bson.M, slot string, demo bool) int {
	uid := text(user, "userId")
	if uid == text(event, "creatorUserId") {
		return 200
	}
	payment, err := latestEventPayment(ctx, db, uid, text(event, "sourceId"), true)
	if err != nil {
		return 503
	}
	if payment == nil {
		return 200
	}
	start := text(event, "startAtIso")
	if slot != "" {
		row, err := events.JoinEventRecord(ctx, db, slot, true)
		if err != nil {
			return 503
		}
		start = cmp.Or(text(row, "startAtIso"), start)
	}
	pricing, _ := event["pricing"].(bson.M)
	return cancelBooking(ctx, db, user, payment, start, pricing["cancellationPolicy"], demo)
}
