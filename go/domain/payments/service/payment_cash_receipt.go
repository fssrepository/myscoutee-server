package service

import (
	"context"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	notify "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/api"
	price "github.com/fssrepository/myscoutee-server/go/domain/payments/api"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"math"
	"regexp"
	"strings"
	"time"
)

type CashReceiptRequest struct {
	RequestID   string  `json:"requestId"`
	PayerUserID string  `json:"payerUserId"`
	Amount      float64 `json:"amount"`
	Currency    string  `json:"currency"`
	Note        string  `json:"note"`
	Method      *string `json:"method"`
}

var cashRequestID = regexp.MustCompile("^[a-fA-F0-9-]{36}$")

func RecordCashReceipt(ctx context.Context, db *mongo.Database, outbox notify.NotificationDelivery, recipient string, req CashReceiptRequest) (bson.M, int) {
	payer := strings.TrimSpace(req.PayerUserID)
	method := "cash"
	if req.Method != nil {
		method = *req.Method
	}
	_, currencyOK := price.CurrencyDigits(req.Currency)
	if !cashRequestID.MatchString(req.RequestID) || !currencyOK || req.Amount <= 0 || req.Amount > 1e9 || math.IsNaN(req.Amount) || math.Abs(price.RoundMoney(req.Amount)-req.Amount) > 0.000001 ||
		util.Length(req.Note) > 1000 || method != "cash" && method != "bank-transfer" || recipient == "" || payer == "" || payer == recipient {
		return nil, 400
	}
	users, err := paymentParticipants(ctx, db, bson.A{payer, recipient})
	if err != nil {
		return nil, 503
	}
	var from, to bson.M
	for _, profile := range users {
		switch text(profile, "userId") {
		case payer:
			from = profile
		case recipient:
			to = profile
		}
	}
	if from == nil || to == nil || from["workspaceGroupId"] != to["workspaceGroupId"] {
		return nil, 404
	}
	id := "cash:" + recipient + ":" + req.RequestID
	note := strings.TrimSpace(req.Note)
	lock := cardLock(id)
	lock.Lock()
	defer lock.Unlock()
	payment, status := paymentRecord(ctx, db, id)
	if status == 404 {
		payment = bson.M{"_id": id, "checkoutSessionId": id, "sourceId": id, "userId": payer, "recipientUserId": recipient, "receiptPayerName": from["name"], "receiptRecipientName": to["name"], "receiptNote": note,
			"provider": method, "status": "approved", "amount": req.Amount, "currency": req.Currency, "auditKind": "payment", "fulfillmentKind": "cash-receipt", "bookingStatus": "received", "createdDate": util.ISO(time.Now())}
		status = savePayment(ctx, db, from, payment, false)
		if status == 409 {
			payment, status = paymentRecord(ctx, db, id)
		}
	}
	if status != 200 {
		return nil, status
	}
	if payment["userId"] != payer || payment["recipientUserId"] != recipient || payment["currency"] != req.Currency || paymentAmount(payment, "amount") != req.Amount || payment["receiptNote"] != note || payment["provider"] != method || payment["status"] == "deleted" {
		return nil, 409
	}
	kind := "payment-cash-received"
	if method == "bank-transfer" {
		kind = "payment-transfer-received"
	}
	payload := map[string]string{"paymentId": id, "notification_title_key": "notification.kind." + kind + ".title", "notification_message_key": "notification.kind." + kind + ".message"}
	if group, ok := to["workspaceGroupId"].(string); ok {
		payload["workspaceGroupId"] = group
	}
	tag := kind + ":" + id
	_, err = outbox.EnqueueOnce(ctx, tag, notify.NotificationIntent{Type: kind, EntityType: "payment", EntityID: id, RecipientScope: "payment-participant", RecipientUserIDs: []string{payer}, Title: "Receipt recorded", Body: text(to, "name") + " recorded a payment receipt.", ClickURL: "/game?payments=1", IconURL: "/assets/logo/heart.webp", BadgeURL: "/assets/logo/heart.webp", Tag: tag, Payload: payload, CreatedUser: recipient})
	if err != nil {
		return nil, 503
	}
	return historyMutation(ctx, db, recipient, payment)
}

func DeleteCashReceipt(ctx context.Context, db *mongo.Database, recipient, id string) (bson.M, int) {
	lock := cardLock(id)
	lock.Lock()
	defer lock.Unlock()
	payment, status := paymentRecord(ctx, db, id)
	if status != 200 {
		return nil, status
	}
	if payment["fulfillmentKind"] != "cash-receipt" || payment["recipientUserId"] != recipient {
		return nil, 404
	}
	id = paymentID(payment)
	currency := strings.ToUpper(text(payment, "currency"))
	if !currencyCode.MatchString(currency) {
		return nil, 409
	}
	payment["status"], payment["accountedSpentAmount"] = "deleted", 0.0
	if _, err := db.Collection("payments").UpdateOne(ctx, bson.M{"_id": payment["_id"], "recipientUserId": recipient, "fulfillmentKind": "cash-receipt"}, bson.M{"$set": bson.M{"status": "deleted", "accountedSpentAmount": 0.0}}); err != nil {
		return nil, 503
	}
	// Each side records its own reversal with the decrement so a retry can finish either side.
	delta := -paymentAmount(payment, "amount")
	for field, user := range map[string]string{"paymentSpentTotals": text(payment, "userId"), "paymentIncomeTotals": recipient} {
		if _, err := db.Collection("users").UpdateOne(ctx, bson.M{"userId": user, "cashReceiptReversals": bson.M{"$ne": id}}, bson.M{"$inc": bson.M{field + "." + currency: delta, "paymentAllTotals." + currency: delta}, "$addToSet": bson.M{"cashReceiptReversals": id}}); err != nil {
			return nil, 503
		}
	}
	return historyMutation(ctx, db, recipient, payment)
}
