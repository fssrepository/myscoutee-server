package service

import (
	"context"
	"maps"
	"strings"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	policy "github.com/fssrepository/myscoutee-base/server/go/domain/access/security"
	shared "github.com/fssrepository/myscoutee-server/go/common/dto"
	affinity "github.com/fssrepository/myscoutee-server/go/domain/affinity/service"
	"github.com/fssrepository/myscoutee-server/go/domain/assets/dto"
	events "github.com/fssrepository/myscoutee-server/go/domain/events/service"
	payments "github.com/fssrepository/myscoutee-server/go/domain/payments/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

func inBookingScope(r bson.M, event, stage string) bool {
	a, b := bookingScope(r)
	return a == event && b == stage
}
func scopedBorrower(r bson.M, event, stage string) bool {
	return text(r, "status") == "accepted" && requestKind(text(r, "requestKind")) == "borrow" && inBookingScope(r, event, stage)
}
func changeAssignmentAmount(req, previous bson.M) bson.M {
	row := maps.Clone(req)
	b, _ := req["booking"].(bson.M)
	booking := maps.Clone(b)
	old, _ := previous["booking"].(bson.M)
	booking["previousTotalAmount"] = 0.0
	if value := bookingAmount(old, "totalAmount"); value != nil {
		booking["previousTotalAmount"] = *value
	}
	if currency := text(old, "currency"); currency != "" {
		booking["currency"] = currency
	}
	row["booking"] = booking
	return row
}
func replacementRequest(req bson.M, q dto.AssetMemberStatusChangeRequest) bson.M {
	row := maps.Clone(req)
	b, _ := req["booking"].(bson.M)
	booking := maps.Clone(b)
	if amount := bookingAmount(booking, "previousTotalAmount"); amount != nil {
		booking["totalAmount"] = *amount
	}
	delete(booking, "previousTotalAmount")
	booking["acceptedPolicyIds"] = util.DistinctIDs(q.AcceptedPolicyIDs)
	booking["paymentSessionId"] = optional(strings.TrimSpace(q.PaymentSessionID))
	row["booking"] = booking
	return row
}

func (w AssetLifecycleWork) MemberAction(ctx context.Context, user bson.M, q dto.AssetMemberStatusChangeRequest) (*dto.AssetMemberStatusChange, string, int) {
	db, actor := w.Outbox.DB, text(user, "userId")
	id, event, sub := strings.TrimSpace(q.AssetID), strings.TrimSpace(q.EventID), strings.TrimSpace(q.SubEventID)
	action := strings.ToLower(strings.TrimSpace(q.Action))
	if actor == "" || actor != strings.TrimSpace(q.ActorUserID) {
		return nil, "", 403
	}
	if id == "" || event == "" || sub == "" || action != "join" && action != "leave" && action != "take-over" {
		return nil, "", 200
	}
	current, err := store.One[bson.M](db.Collection("assets").FindOne(ctx, bson.M{"assetId": id}))
	if err != nil {
		return nil, "", 503
	}
	if current == nil || text(*current, "status") == "T" {
		return nil, "", 200
	}
	asset := *current
	rows := assetRequests(asset)
	var prior bson.M
	index := -1
	for i, r := range rows {
		if !deletedRequest(r) && requestKind(text(r, "requestKind")) != "manual" && text(r, "userId") == actor && inBookingScope(r, event, sub) {
			prior, index = r, i
			break
		}
	}
	prev := text(prior, "status")
	if prior != nil && prev != "accepted" {
		prev = "pending"
	}
	result := &dto.AssetMemberStatusChange{AssetID: id, EventID: event, SubEventID: sub, UserID: actor, PreviousStatus: nonblank(prev), Status: prev}
	if action == "join" && prior != nil {
		return result, "", 200
	}
	if action != "join" && prior == nil {
		return nil, "", 200
	}
	manager, err := events.ScopedAssetManager(ctx, db, id, event, sub)
	if err != nil {
		return nil, "", 503
	}
	pending, _ := asset["pendingAssignmentPayment"].(bson.M)
	var pair payments.AssetPaymentReplacement
	leavingManager, remaining := false, false
	switch action {
	case "join":
		requests, err := normalizedRequests([]*shared.AssetMemberRequest{q.Request})
		if err != nil || len(requests) == 0 {
			return nil, "", 200
		}
		req := requests[0].(bson.M)
		if text(req, "userId") != actor || text(req, "requestKind") != "borrow" || text(req, "status") != "pending" || !inBookingScope(req, event, sub) {
			return nil, "", 200
		}
		if requestsByID(rows)[requestID(req)] != nil {
			return nil, "", 200
		}
		rows = append(rows, req)
		result.Status = "pending"
		result.PendingMemberDelta = 1
	case "leave":
		rows[index] = maps.Clone(prior)
		rows[index]["status"] = "D"
		result.Status = "deleted"
		if prev == "accepted" {
			result.AcceptedMemberDelta = -1
		} else {
			result.PendingMemberDelta = -1
		}
		leavingManager = prev == "accepted" && actor == manager
		if leavingManager {
			for i, r := range rows {
				if scopedBorrower(r, event, sub) && text(r, "userId") != actor {
					remaining = true
					rows[i] = changeAssignmentAmount(r, prior)
				}
			}
		}
	case "take-over":
		from := strings.TrimSpace(q.PreviousManagerUserID)
		if !scopedBorrower(prior, event, sub) || from == "" || from == actor || !acceptedPolicies(asset, q.AcceptedPolicyIDs) {
			return nil, "", 200
		}
		if actor == manager && pending == nil {
			return result, "", 200
		}
		if manager != actor && manager != from {
			return nil, "", 200
		}
		var previous bson.M
		for _, r := range rows {
			if deletedRequest(r) && requestKind(text(r, "requestKind")) == "borrow" && text(r, "userId") == from && inBookingScope(r, event, sub) {
				previous = r
				break
			}
		}
		if previous == nil {
			return nil, "", 200
		}
		old, _ := previous["booking"].(bson.M)
		var code int
		pair, code = payments.ValidateAssetPaymentReplacement(ctx, db, text(old, "paymentSessionId"), strings.TrimSpace(q.PaymentSessionID), from, actor, id, event, sub)
		if code != 200 {
			return nil, "", code
		}
		rows[index] = replacementRequest(prior, q)
	}
	owner := text(asset, "ownerUserId")
	profiles, err := requestProfiles(ctx, db, []string{actor, owner})
	if err != nil {
		return nil, "", 503
	}
	patch, err := memberRequestsPatch(ctx, db, asset, rows, profiles[actor], util.ISO(time.Now()), actor)
	if err != nil {
		return nil, "", 503
	}
	if action != "take-over" {
		var allowed bool
		if remaining {
			allowed, err = policy.Allows(ctx, db, "asset.borrow.cancel", actor, actor, id, map[string]bool{"actorCanManageAsset": true})
		} else {
			allowed, err = allowRequestChanges(ctx, db, user, asset, patch, false)
		}
		if err != nil {
			return nil, "", 503
		}
		if !allowed {
			return nil, "", 200
		}
	}
	var deferred string
	if remaining {
		// The successor settles this payment when the assignment changes hands.
		deferred = requestID(prior)
	}
	changes, code := requestPayments(ctx, db, asset, patch, deferred)
	if code != 200 {
		return nil, "", code
	}
	paid := pair.Predecessor != ""
	if paid {
		intent := bson.M{"eventId": event, "subEventId": sub, "requestId": requestID(prior), "predecessor": pair.Predecessor, "successor": pair.Successor}
		if pending == nil {
			asset, code = persistAsset(ctx, db, asset, bson.M{"pendingAssignmentPayment": intent})
			if code != 200 {
				return nil, "", code
			}
		} else if !maps.Equal(intent, pending) {
			return nil, "", 409
		}
	} else if action == "take-over" && pending != nil {
		return nil, "", 409
	}
	if action == "take-over" && manager != actor {
		transferred, err := events.TransferScopedAssetManager(ctx, db, event, sub, id, manager, actor)
		if err != nil {
			return nil, "", 503
		}
		if !transferred {
			if paid && pending == nil {
				actual, err := events.ScopedAssetManager(ctx, db, id, event, sub)
				if err != nil {
					return nil, "", 503
				}
				if actual != actor {
					if _, err = updateAssetSnapshot(ctx, db, asset, bson.M{}, "pendingAssignmentPayment"); err != nil {
						return nil, "", 503
					}
				}
			}
			return nil, "", 200
		}
	}
	if paid {
		if code = changes.Apply(ctx, db, text(asset, "title"), w.Outbox.Demo); code != 200 {
			return nil, "", code
		}
	}
	saved, code := persistAsset(ctx, db, asset, patch)
	if code == 200 && syncAssetRequestProjection(ctx, db, asset, saved) != nil {
		code = 503
	}
	if code == 200 && !paid {
		code = changes.Apply(ctx, db, text(saved, "title"), w.Outbox.Demo)
	}
	if code == 200 && action == "take-over" {
		code = pair.Complete(ctx, db, w.Outbox.Demo, actor, event, sub)
		if code == 200 && paid {
			saved, err = updateAssetSnapshot(ctx, db, saved, bson.M{}, "pendingAssignmentPayment")
			if err != nil {
				code = 503
			} else if saved == nil {
				code = 409
			}
		}
	}
	if code != 200 {
		// Do not reverse ownership after an indeterminate provider or database reply.
		if action == "take-over" && !paid && code < 500 {
			if _, err = events.TransferScopedAssetManager(ctx, db, event, sub, id, actor, manager); err != nil {
				return nil, "", 503
			}
		}
		return nil, "", code
	}
	key := "asset.requests.changed"
	if action == "take-over" {
		key = "asset.assignment.taken-over"
		err = assignmentNotices(ctx, db, w.Outbox, saved, event, sub, strings.TrimSpace(q.PreviousManagerUserID), actor, pair.Predecessor)
	} else {
		change := ScopedAssetChange{Before: asset, After: saved}
		err = change.Notify(ctx, db, event, sub, actor, w.Outbox)
		if err == nil && remaining {
			err = assignmentNotices(ctx, db, w.Outbox, saved, event, sub, actor, "", "")
		}
	}
	if err != nil || affinity.AssetRequestsChanged(ctx, db, id, actor) != nil || w.Refresh(ctx, db, owner) != nil {
		return nil, "", 503
	}
	if leavingManager && !remaining {
		state, err := ResourceChanges(db, w.Outbox, w.Refresh).RemoveAssignment(ctx, user, shared.ActivitySubEventAssetRemovalRequest{OwnerID: event, SubEventID: sub, AssetID: id})
		if err != nil {
			return nil, "", 503
		}
		result.ResourceAssignmentRemoved = state != nil
	}
	if action == "take-over" {
		u, err := store.One[bson.M](db.Collection("users").FindOne(ctx, bson.M{"userId": actor}, options.FindOne().SetProjection(bson.M{"paymentSpentTotals": 1, "paymentIncomeTotals": 1, "paymentAllTotals": 1})))
		if err != nil {
			return nil, "", 503
		}
		if u != nil {
			result.PaymentTotals = map[string]any{}
			for field, name := range map[string]string{"paymentSpentTotals": "outgoing", "paymentIncomeTotals": "incoming", "paymentAllTotals": "all"} {
				v, _ := (*u)[field].(bson.M)
				if v == nil {
					v = bson.M{}
				}
				result.PaymentTotals[name] = v
			}
		}
	}
	return result, key, 200
}
