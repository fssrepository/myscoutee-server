package service

import (
	"cmp"
	"context"
	"slices"
	"strings"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	notify "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/api"
	"github.com/fssrepository/myscoutee-server/go/domain/events/dto"
	events "github.com/fssrepository/myscoutee-server/go/domain/events/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
)

type EventActionRequest struct {
	dto.CheckoutRequest
	BookingConfirmed bool   `json:"bookingConfirmed"`
	PaymentSessionID string `json:"paymentSessionId"`
}

func requireCashOnly(ctx context.Context, db *mongo.Database, demo bool) *PaymentError {
	var active string
	if demo {
		provider, status := demoProvider(ctx, false)
		if status != 200 {
			return paymentFailure(status)
		}
		active, _ = provider.(string)
	} else {
		var err error
		active, err = providerID(ctx, db)
		if err != nil {
			return paymentFailure(503)
		}
	}
	if active == "stripe" || active == "barion" {
		changed := providerChanged(active)
		changed.Status = 409
		return changed
	}
	return nil
}

func JoinCheckout(ctx context.Context, db *mongo.Database, demo bool, user bson.M, outbox notify.NotificationDelivery, req EventActionRequest) (*events.JoinOutcome, *PaymentError) {
	uid := text(user, "userId")
	source, slot, session := strings.TrimSpace(req.SourceID), strings.TrimSpace(req.SlotSourceID), strings.TrimSpace(req.PaymentSessionID)
	state := strings.TrimSpace(req.CheckoutState)
	if req.BookingConfirmed && req.TotalAmount > 0 && strings.EqualFold(state, "confirmed") && session == "" {
		if err := requireCashOnly(ctx, db, demo); err != nil {
			return nil, err
		}
	}
	if uid == "" || source == "" {
		return nil, paymentFailure(400)
	}
	req.UserID, req.SourceID, req.SlotSourceID, req.CheckoutState = uid, source, slot, state
	reason := ""
	switch state {
	case "waiting":
		reason = "waitlist"
	case "approval-pending":
		reason = "approval"
	case "":
		reason = strings.TrimSpace(req.PendingReason)
	}
	req.PendingReason = reason
	plan, code := events.PrepareJoin(ctx, db, user, source, slot, session, reason)
	if code != 200 {
		return nil, paymentFailure(code)
	}
	if plan.InitialResult != nil {
		return &events.JoinOutcome{Result: plan.InitialResult}, nil
	}
	payment, status := EventPayment(ctx, db, session, uid, source)
	if status != 200 {
		return nil, paymentFailure(status)
	}
	if state != "" {
		if slices.ContainsFunc(req.BasketItems, func(item *dto.CheckoutBasketItem) bool { return item != nil }) {
			priced, status := RepriceCheckout(ctx, db, user, req.CheckoutRequest)
			if status != 200 {
				return nil, paymentFailure(status)
			}
			if _, status = SaveBasket(ctx, db, user, priced); status != 200 {
				return nil, paymentFailure(status)
			}
		} else if _, err := UpdateBasketState(ctx, db, user, dto.CheckoutStateChange{SourceID: source, CheckoutState: state, CheckoutSessionID: session}); err != nil {
			return nil, paymentFailure(503)
		}
	}
	result, status := plan.Apply(ctx, db, user, outbox, req.BookingConfirmed, session)
	if status != 200 {
		return nil, paymentFailure(503)
	}
	if result.Booking != nil {
		if finalizeBasketReservation(ctx, db, uid, source, false, payment != nil) != nil {
			return nil, paymentFailure(503)
		}
		if payment != nil {
			pricing, _ := plan.Event["pricing"].(bson.M)
			if status = recordBooking(ctx, db, user, payment, result.Booking, text(result.Result, "slotSourceId"), pricing["cancellationPolicy"]); status != 200 {
				return nil, paymentFailure(503)
			}
		}
	} else if plan.Pending && len(req.BasketItems) > 0 && (state == "waiting" || state == "approval-pending") {
		if err := notifyBasketUpdate(ctx, outbox, plan, user); err != nil {
			return nil, paymentFailure(503)
		}
	}
	return result, nil
}

func recordBooking(ctx context.Context, db *mongo.Database, user, payment, event bson.M, slot string, policy any) int {
	payment["slotSourceId"] = nil
	if slot != "" {
		payment["slotSourceId"] = slot
	}
	for key, source := range map[string]string{"bookingStartAtIso": "startAtIso", "bookingEndAtIso": "endAtIso"} {
		if v := text(event, source); v != "" {
			payment[key] = v
		}
	}
	payment["cancellationPolicy"] = policy
	if payment["bookingStatus"] != "joined" || text(payment, "joinedAtIso") == "" {
		payment["joinedAtIso"] = util.ISO(time.Now())
	}
	payment["bookingStatus"] = "joined"
	if text(payment, "refundStatus") == "" {
		payment["refundStatus"] = "none"
	}
	return savePayment(ctx, db, user, payment, true)
}

func notifyBasketUpdate(ctx context.Context, outbox notify.NotificationDelivery, plan *events.JoinPlan, user bson.M) error {
	event := plan.Event
	source, uid := text(event, "sourceId"), text(user, "userId")
	admins, _ := plan.Before["admins"].([]string)
	recipients := util.DistinctIDs(append([]string{text(event, "creatorUserId")}, admins...))
	recipients = slices.DeleteFunc(recipients, func(v string) bool { return v == uid })
	if len(recipients) == 0 {
		return nil
	}
	title, name := cmp.Or(text(event, "title"), "event"), cmp.Or(text(user, "name"), uid)
	reason := plan.Kind
	heading, body := "Booking update needs re-approval", name+" updated the checkout basket for "+title+". Please re-approve the request."
	if reason == "waitlist" {
		heading, body = "Waitlist basket updated", name+" updated the waiting-list basket for "+title+". Review the new selection."
	} else if reason != "approval" {
		reason = ""
	}
	const kind = "event-checkout-basket-updated"
	payload := map[string]string{"eventId": source, "eventTitle": text(event, "title"), "memberUserId": uid, "memberName": name, "pendingReason": reason, "checkoutAction": "basket-update", "updatedAt": util.ISO(time.Now())}
	_, err := outbox.Enqueue(ctx, notify.NotificationIntent{Type: kind, EntityType: "event", EntityID: source, RecipientScope: "event-admins", RecipientUserIDs: recipients, Title: heading, Body: body, ClickURL: "/game", IconURL: cmp.Or(text(event, "imageUrl"), "/assets/logo/heart.webp"), BadgeURL: "/assets/logo/heart.webp", Tag: kind + "-" + source + "-" + uid, Payload: payload, CreatedUser: uid})
	return err
}

// Recover the checkout from the saved payment, never from webhook-supplied profile or basket data.
func FulfillWebhook(ctx context.Context, db *mongo.Database, demo bool, outbox notify.NotificationDelivery, payment bson.M) (bson.M, *events.JoinOutcome, int) {
	uid, session, id := text(payment, "userId"), text(payment, "checkoutSessionId"), paymentID(payment)
	user, err := store.One[bson.M](db.Collection("users").FindOne(ctx, bson.M{"userId": uid, "deletedAtIso": bson.M{"$in": bson.A{nil, ""}}}))
	if err != nil {
		return nil, nil, 503
	}
	if user == nil || session == "" {
		return nil, nil, FinishWebhook(ctx, db, demo, id, false)
	}
	req := EventActionRequest{PaymentSessionID: session, BookingConfirmed: true}
	req.UserID, req.SourceID, req.SlotSourceID = uid, text(payment, "sourceId"), text(payment, "slotSourceId")
	req.OptionalSubEventIDs = accounts.ProfileStrings(payment["optionalSubEventIds"])
	req.AcceptedPolicyIDs = accounts.ProfileStrings(payment["acceptedPolicyIds"])
	req.AppliedPromoCodes = accounts.ProfileStrings(payment["appliedPromoCodes"])
	req.CheckoutState, req.TotalAmount, req.Currency = "pay", paymentAmount(payment, "amount"), text(payment, "currency")
	req.BasketItems, err = auditEntries[*dto.CheckoutBasketItem](payment, "basketItems")
	if err != nil {
		return nil, nil, 503
	}
	req.PricingSummaryRows, err = auditEntries[dto.PricingSummaryRow](payment, "pricingSummaryRows")
	if err != nil {
		return nil, nil, 503
	}
	req.LineItems, err = auditEntries[dto.CheckoutLineItem](payment, "lineItems")
	if err != nil {
		return nil, nil, 503
	}
	for _, item := range req.BasketItems {
		pair := dto.CheckoutAssetSelection{SubEventID: item.SubEventID, ResourceType: item.ResourceType}
		if pair.SubEventID != "" && pair.ResourceType != "" && !slices.Contains(req.AssetSelections, pair) {
			req.AssetSelections = append(req.AssetSelections, pair)
		}
	}
	joined, failure := JoinCheckout(ctx, db, demo, *user, outbox, req)
	if failure != nil {
		if failure.Status >= 500 || text(payment, "bookingStatus") == "joined" {
			return nil, nil, 503
		}
		return nil, nil, FinishWebhook(ctx, db, demo, id, false)
	}
	accepted := joined.Result["membershipStatus"] == "accepted"
	if accepted {
		if _, err = UpdateBasketState(ctx, db, *user, dto.CheckoutStateChange{SourceID: req.SourceID, CheckoutState: "pay", ResultState: "succeeded", CheckoutSessionID: session}); err != nil {
			return nil, nil, 503
		}
	}
	return *user, joined, FinishWebhook(ctx, db, demo, id, accepted)
}

func EventPayment(ctx context.Context, db *mongo.Database, session, uid, source string) (bson.M, int) {
	if strings.TrimSpace(session) == "" {
		return nil, 200
	}
	row, err := paymentBySession(ctx, db, session)
	if err != nil {
		return nil, 503
	}
	if row != nil && (text(row, "userId") != uid || text(row, "sourceId") != source) {
		return nil, 403
	}
	return row, 200
}

func RecordSyncedBooking(ctx context.Context, db *mongo.Database, user, payment bson.M, q *dto.EventSyncRequest) int {
	if payment == nil {
		return 200
	}
	value := func(p *string) string {
		if p == nil {
			return ""
		}
		return strings.TrimSpace(*p)
	}
	var slot, start, end string
	if q.NextSlot != nil {
		slot, start, end = value(q.NextSlot.ID), value(q.NextSlot.StartAtISO), value(q.NextSlot.EndAtISO)
	}
	event := bson.M{"startAtIso": cmp.Or(start, value(q.StartAtISO)), "endAtIso": cmp.Or(end, value(q.EndAtISO))}
	var policy any
	if q.Pricing != nil {
		policy = q.Pricing.CancellationPolicy
	}
	return recordBooking(ctx, db, user, payment, event, slot, policy)
}
