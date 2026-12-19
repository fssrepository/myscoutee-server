package service

import (
	"cmp"
	"context"
	"slices"
	"strings"
	"time"

	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"go.mongodb.org/mongo-driver/v2/mongo"
)

type AssetPaymentReplacement struct {
	Predecessor, Successor string
}

func ValidateAssetPaymentReplacement(ctx context.Context, db *mongo.Database, prior, next, from, to, id, event, stage string) (AssetPaymentReplacement, int) {
	var pair AssetPaymentReplacement
	if prior == "" {
		if next != "" {
			return pair, 409
		}
		return pair, 200
	}
	if next == "" || from == "" || to == "" || from == to || id == "" {
		return pair, 400
	}
	old, err := paymentBySession(ctx, db, prior)
	if err != nil {
		return pair, 503
	}
	current, err := paymentBySession(ctx, db, next)
	if err != nil {
		return pair, 503
	}
	if old == nil || current == nil {
		return pair, 404
	}
	if text(old, "userId") != from || text(current, "userId") != to || text(old, "sourceId") != id || text(current, "sourceId") != id {
		return pair, 409
	}
	for k, expected := range map[string]string{"contextEventId": event, "contextSubEventId": stage} {
		if value := text(current, k); expected != "" && value != "" && value != expected {
			return pair, 409
		}
		if value := text(old, k); expected != "" && value != "" && value != expected {
			return pair, 409
		}
	}
	if !slices.Contains([]string{"authorized", "captured", "approved"}, text(current, "status")) || text(current, "bookingStatus") == "cancelled" || text(current, "refundStatus") == "full" {
		return pair, 409
	}
	if !strings.EqualFold(cmp.Or(text(old, "currency"), "USD"), cmp.Or(text(current, "currency"), "USD")) || paymentAmount(old, "amount") != paymentAmount(current, "amount") {
		return pair, 409
	}
	if linked := text(old, "successorPaymentId"); linked != "" && linked != paymentID(current) {
		return pair, 409
	}
	if linked := text(current, "predecessorPaymentId"); linked != "" && linked != paymentID(old) {
		return pair, 409
	}
	return AssetPaymentReplacement{paymentID(old), paymentID(current)}, 200
}

func (pair AssetPaymentReplacement) Complete(ctx context.Context, db *mongo.Database, demo bool, actor, event, stage string) int {
	if pair.Predecessor == "" {
		return 200
	}
	old, code := paymentRecord(ctx, db, pair.Predecessor)
	if code != 200 {
		return code
	}
	next, code := paymentRecord(ctx, db, pair.Successor)
	if code != 200 {
		return code
	}
	now := util.ISO(time.Now())
	prev, following := text(next, "predecessorPaymentId"), text(old, "successorPaymentId")
	if text(next, "userId") != actor || prev != "" && prev != pair.Predecessor || following != "" && following != pair.Successor {
		return 409
	}
	if prev == "" {
		next["predecessorPaymentId"], next["contextEventId"], next["contextSubEventId"] = pair.Predecessor, event, stage
		next["bookingStatus"] = "joined"
		next["joinedAtIso"] = cmp.Or(text(next, "joinedAtIso"), now)
		next["refundStatus"] = cmp.Or(text(next, "refundStatus"), "none")
		profile, err := paymentProfile(ctx, db, next)
		if err != nil {
			return 503
		}
		if code = savePayment(ctx, db, profile, next, true); code != 200 {
			return code
		}
	}
	if following == "" {
		old["successorPaymentId"] = pair.Successor
		old["refundRequestStatus"], old["refundReviewedAtIso"], old["refundReviewedByUserId"] = "approved", now, actor
		profile, err := paymentProfile(ctx, db, old)
		if err != nil {
			return 503
		}
		if code = savePayment(ctx, db, profile, old, true); code != 200 {
			return code
		}
	}
	if text(old, "refundStatus") == "full" {
		_, code = saveRefundHistory(ctx, db, old)
		return code
	}
	_, code = approvePolicyRefund(ctx, db, demo, pair.Predecessor, now, paymentAmount(old, "amount"), text(old, "currency"), "assignment-manager-takeover", "The predecessor payment was refunded after the successor paid and took over the Asset assignment.")
	return code
}
