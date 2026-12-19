package service

import (
	"cmp"
	"context"
	"fmt"
	"strings"
	"time"

	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	price "github.com/fssrepository/myscoutee-server/go/domain/payments/api"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
)

type assetPaymentChange struct {
	payment, previous, booking bson.M
	policy                     any
	cancel                     bool
}
type AssetPayments []assetPaymentChange

func assetQuantity(b bson.M) int { return max(1, accounts.Count(b["quantity"])) }

// Validate every changed session before persisting the asset. A booking cannot
// reassign a payment from a different payer or resource.
func (changes *AssetPayments) Prepare(ctx context.Context, db *mongo.Database, id string, previous, next bson.M, oldPolicy, policy any) int {
	old, _ := previous["booking"].(bson.M)
	booking, _ := next["booking"].(bson.M)
	prev, session := text(old, "paymentSessionId"), text(booking, "paymentSessionId")
	if session == "" && next != nil {
		return 200
	}
	if prev != "" && session != prev {
		payment, code := EventPayment(ctx, db, prev, text(previous, "userId"), id)
		if code != 200 {
			return code
		}
		if payment == nil {
			return 403
		}
		*changes = append(*changes, assetPaymentChange{payment: payment, booking: old, policy: oldPolicy, cancel: true})
	}
	if session == "" {
		return 200
	}
	if session == prev && assetQuantity(old) == assetQuantity(booking) && paymentAmount(old, "totalAmount") == paymentAmount(booking, "totalAmount") && text(previous, "userId") == text(next, "userId") {
		return 200
	}
	payment, code := EventPayment(ctx, db, session, text(next, "userId"), id)
	if code != 200 {
		return code
	}
	if payment == nil {
		return 403
	}
	change := assetPaymentChange{payment: payment, booking: booking, policy: policy}
	if session == prev {
		change.previous = old
	}
	*changes = append(*changes, change)
	return 200
}

func (changes AssetPayments) Apply(ctx context.Context, db *mongo.Database, title string, demo bool) int {
	for _, change := range changes {
		p, b := change.payment, change.booking
		if change.previous != nil {
			if code := change.revise(ctx, db, title); code != 200 {
				return code
			}
			continue
		}
		profile, err := paymentProfile(ctx, db, p)
		if err != nil {
			return 503
		}
		if change.cancel {
			if code := cancelBooking(ctx, db, profile, p, text(b, "startAtIso"), change.policy, demo); code != 200 {
				return code
			}
			continue
		}
		p["contextEventId"], p["contextSubEventId"] = optional(text(b, "eventId")), optional(text(b, "subEventId"))
		if p["fulfillmentKind"] == "client" && (p["status"] == "authorized" || p["status"] == "captured") && p["fulfillmentStatus"] != "succeeded" {
			p["fulfillmentStatus"], p["lastGatewayError"] = "succeeded", nil
		}
		slot := cmp.Or(text(b, "slotKey"), text(b, "subEventId"))
		if code := recordBooking(ctx, db, profile, p, b, slot, change.policy); code != 200 {
			return code
		}
	}
	return 200
}

func (c assetPaymentChange) revise(ctx context.Context, db *mongo.Database, title string) int {
	p, err := latestRevision(ctx, db, c.payment)
	if err != nil {
		return 503
	}
	before, b := c.previous, c.booking
	old := paymentAmount(p, "amount")
	if storedAmount(b, "previousTotalAmount") != nil {
		old = paymentAmount(b, "previousTotalAmount")
	} else if storedAmount(before, "totalAmount") != nil {
		old = paymentAmount(before, "totalAmount")
	}
	total := paymentAmount(b, "totalAmount")
	previous, quantity := assetQuantity(before), assetQuantity(b)
	if before["quantity"] == nil {
		previous = max(1, accounts.Count(p["bookingQuantity"]))
	}
	if old == total && previous == quantity {
		return 200
	}
	now := util.ISO(time.Now())
	source := text(p, "sourceId")
	delta := price.RoundMoney(total - old)
	currency := strings.ToUpper(cmp.Or(text(b, "currency"), "USD"))
	row := bson.M{"_id": bson.NewObjectID(), "provider": cmp.Or(text(p, "provider"), "audit"), "status": cmp.Or(text(p, "status"), "approved"),
		"amount": total, "currency": currency, "checkoutSessionId": "audit_revision_" + util.UUID(), "basketItems": bson.A{},
		"pricingSummaryRows": bson.A{
			bson.M{"key": "base-payment-audit", "label": "asset.borrow.payment.previous.total", "amount": old, "currency": currency},
			bson.M{"key": "quantity-adjustment", "label": "asset.borrow.payment.quantity.adjustment", "detail": fmt.Sprintf("%d → %d", previous, quantity), "amount": delta, "currency": currency}},
		"lineItems":     bson.A{bson.M{"id": "resource:" + source, "kind": "resource", "label": cmp.Or(title, "Asset booking"), "detail": text(b, "timeframe"), "amount": total, "currency": currency}},
		"bookingStatus": cmp.Or(text(p, "bookingStatus"), "joined"), "joinedAtIso": now, "refundStatus": "none", "auditKind": "booking_price_revision",
		"revisionRootSessionId": revisionRoot(p), "supersedesPaymentId": paymentID(p), "revisionNumber": accounts.Count(p["revisionNumber"]) + 1, "adjustmentAmount": delta, "bookingQuantity": quantity, "createdDate": now}
	for _, key := range []string{"userId", "recipientUserId", "sourceId", "slotSourceId", "bookingStartAtIso", "optionalSubEventIds", "acceptedPolicyIds", "appliedPromoCodes", "cancellationPolicy"} {
		row[key] = p[key]
	}
	return savePayment(ctx, db, nil, row, false)
}
