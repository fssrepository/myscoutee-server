package service

import (
	"cmp"
	"context"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	notify "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/api"
	"github.com/fssrepository/myscoutee-server/go/domain/events/dto"
	events "github.com/fssrepository/myscoutee-server/go/domain/events/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"slices"
	"strings"
)

type EventPaymentRequest struct {
	SourceID          string               `json:"sourceId"`
	SlotSourceID      string               `json:"slotSourceId"`
	CheckoutSessionID string               `json:"checkoutSessionId"`
	Checkout          *dto.CheckoutRequest `json:"checkoutRequest"`
}

func latestOpenEventPayment(ctx context.Context, db *mongo.Database, uid, source string) (bson.M, error) {
	return latestEventPayment(ctx, db, uid, source, false)
}
func latestEventPayment(ctx context.Context, db *mongo.Database, uid, source string, joined bool) (bson.M, error) {
	rows, err := openEventPayments(ctx, db, uid, source, joined, nil)
	if err != nil {
		return nil, err
	}
	return rows[source], nil
}

func PendingEventJoinIDs(ctx context.Context, db *mongo.Database, uid string, ids []string) (map[string]bool, error) {
	pending := map[string]bool{}
	if uid == "" || len(ids) == 0 {
		return pending, nil
	}
	rows, err := openEventPayments(ctx, db, uid, bson.M{"$in": ids}, false, bson.M{"_id": 0, "sourceId": 1, "bookingStatus": 1, "joinedAtIso": 1, "createdDate": 1})
	if err != nil {
		return nil, err
	}
	for id, row := range rows {
		if text(row, "bookingStatus") != "joined" {
			pending[id] = true
		}
	}
	return pending, nil
}

func openEventPayments(ctx context.Context, db *mongo.Database, uid string, source any, joined bool, fields bson.M) (map[string]bson.M, error) {
	filter := bson.M{"userId": uid, "sourceId": source, "auditKind": bson.M{"$in": bson.A{nil, "", "payment"}}, "bookingStatus": bson.M{"$ne": "cancelled"}, "refundStatus": bson.M{"$ne": "full"}}
	if joined {
		filter["bookingStatus"] = "joined"
	}
	opts := options.Find()
	if fields != nil {
		opts.SetProjection(fields)
	}
	rows, err := store.Find[bson.M](ctx, db.Collection("payments"), filter, opts)
	if err != nil {
		return nil, err
	}
	best := map[string]bson.M{}
	date := func(row bson.M) int64 {
		return util.SortableDate(cmp.Or(text(row, "joinedAtIso"), text(row, "createdDate")))
	}
	for _, row := range rows {
		id := text(row, "sourceId")
		if current := best[id]; current == nil || date(row) > date(current) {
			best[id] = row
		}
	}
	return best, nil
}

func PayEventCheckout(ctx context.Context, db *mongo.Database, demo bool, user bson.M, outbox notify.NotificationDelivery, req EventPaymentRequest, provider string) (*events.JoinOutcome, *PaymentError) {
	uid, source := text(user, "userId"), strings.TrimSpace(req.SourceID)
	if uid == "" || source == "" {
		return nil, paymentFailure(400)
	}
	var basket *dto.CheckoutBasket
	method := ""
	if q := req.Checkout; q != nil {
		method = q.PaymentMethodID
		if len(q.BasketItems) > 0 {
			submitted := *q
			submitted.UserID, submitted.SourceID, submitted.SlotSourceID = uid, source, cmp.Or(strings.TrimSpace(q.SlotSourceID), strings.TrimSpace(req.SlotSourceID))
			submitted.CheckoutState, submitted.PendingReason = "confirmed", ""
			var status int
			basket, status = SaveBasket(ctx, db, user, &submitted)
			if status != 200 {
				return nil, paymentFailure(status)
			}
		}
	}
	if basket == nil {
		var err error
		basket, err = LoadBasket(ctx, db, uid, source)
		if err != nil {
			return nil, paymentFailure(503)
		}
	}
	if basket == nil || len(basket.Items) == 0 {
		return nil, nil
	}
	slot := strings.TrimSpace(req.SlotSourceID)
	if basket.SlotSourceID != nil && strings.TrimSpace(*basket.SlotSourceID) != "" {
		slot = strings.TrimSpace(*basket.SlotSourceID)
	}
	target := cmp.Or(slot, source)
	snapshot, err := events.JoinSnapshot(ctx, db, target)
	if err != nil {
		return nil, paymentFailure(503)
	}
	accepted, _ := snapshot["acceptedMemberUserIds"].([]string)
	record, err := events.JoinEventRecord(ctx, db, target, slot != "")
	if err != nil {
		return nil, paymentFailure(503)
	}
	if record != nil && (record["workspaceGroupId"] != user["workspaceGroupId"] || slot != "" && text(record, "parentEventId") != source) {
		return nil, paymentFailure(403)
	}
	update := func(state, result, session string) error {
		_, err := UpdateBasketState(ctx, db, user, dto.CheckoutStateChange{SourceID: source, CheckoutState: state, ResultState: result, CheckoutSessionID: session})
		return err
	}
	if events.JoinRecordFull(record) {
		prior, err := latestOpenEventPayment(ctx, db, uid, target)
		if err != nil {
			return nil, paymentFailure(503)
		}
		if text(prior, "bookingStatus") != "joined" {
			if update("waiting", "", "") != nil {
				return nil, paymentFailure(503)
			}
			return &events.JoinOutcome{Result: events.JoinResult(record, snapshot, source, slot, "pending", "waitlist", "", false)}, nil
		}
	}
	if record == nil {
		record, err = events.JoinEventRecord(ctx, db, source, false)
		if err != nil {
			return nil, paymentFailure(503)
		}
	}
	pay := dto.CheckoutRequest{UserID: uid, SourceID: source, SlotSourceID: slot, CheckoutState: "pay", PricingSummaryRows: basket.PricingSummaryRows, LineItems: basket.LineItems, TotalAmount: basket.TotalAmount, Currency: basket.Currency, AppliedPromoCodes: basket.AppliedPromoCodes, PaymentMethodID: method}
	for i, item := range basket.Items {
		pay.BasketItems = append(pay.BasketItems, &basket.Items[i])
		pay.OptionalSubEventIDs = append(pay.OptionalSubEventIDs, item.SubEventID)
	}
	pay.OptionalSubEventIDs = util.DistinctIDs(pay.OptionalSubEventIDs)
	session, failure := AuthorizeCheckout(ctx, db, user, demo, pay, provider, req.CheckoutSessionID, "event_join")
	if failure != nil {
		return nil, failure
	}
	if session.Mode == "gateway" && !slices.Contains([]string{"authorized", "captured", "approved"}, session.Status) {
		if update("pay", "pending", session.ID) != nil {
			return nil, paymentFailure(503)
		}
		result := events.JoinResult(record, snapshot, source, slot, "payment_pending", "", session.ID, false)
		result["reason"], result["paymentStatus"], result["paymentUrl"] = "payment_authorization_pending", session.Status, session.PaymentURL
		return &events.JoinOutcome{Result: result}, nil
	}
	var joined *events.JoinOutcome
	if slices.Contains(accepted, uid) {
		joined = &events.JoinOutcome{Result: events.JoinResult(record, snapshot, source, slot, "accepted", "", session.ID, false)}
	} else {
		join := EventActionRequest{CheckoutRequest: dto.CheckoutRequest{UserID: uid, SourceID: source, SlotSourceID: slot, OptionalSubEventIDs: pay.OptionalSubEventIDs, AppliedPromoCodes: basket.AppliedPromoCodes}, BookingConfirmed: true, PaymentSessionID: session.ID}
		joined, failure = JoinCheckout(ctx, db, demo, user, outbox, join)
		if failure != nil {
			if failure.Status < 500 && update("pay", "failed", session.ID) != nil {
				return nil, paymentFailure(503)
			}
			return nil, failure
		}
	}
	state, result := "pay", "succeeded"
	if joined.Result["membershipStatus"] != "accepted" {
		state, result = "confirmed", ""
		switch joined.Result["pendingReason"] {
		case "approval":
			state = "approval-pending"
		case "waitlist":
			state = "waiting"
		}
	}
	if update(state, result, session.ID) != nil {
		return nil, paymentFailure(503)
	}
	return joined, nil
}
