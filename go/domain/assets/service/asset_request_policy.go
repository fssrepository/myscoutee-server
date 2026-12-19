package service

import (
	"context"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	policy "github.com/fssrepository/myscoutee-base/server/go/domain/access/security"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	access "github.com/fssrepository/myscoutee-server/go/domain/access/security"
	payments "github.com/fssrepository/myscoutee-server/go/domain/payments/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"maps"
	"reflect"
	"slices"
)

func requestsByID(rows []bson.M) map[string]bson.M {
	out := map[string]bson.M{}
	for _, r := range rows {
		if id := requestID(r); id != "" {
			out[id] = r
		}
	}
	return out
}

func preserveRequestAudits(before, patch bson.M, full bool) {
	prior, next := assetRequests(before), assetRequests(patch)
	byID := requestsByID(next)
	for _, r := range prior {
		if byID[requestID(r)] != nil {
			continue
		}
		row := r
		if !deletedRequest(row) {
			row = maps.Clone(r)
			row["status"] = "D"
		}
		next = append(next, row)
	}
	patch["requests"] = deduplicateRequests(next)
	if full {
		return
	}
	// A request-only edit keeps the ordering of pre-existing requests.
	rows := assetRequests(patch)
	byID = requestsByID(rows)
	merged := bson.A{}
	for _, list := range [][]bson.M{prior, rows} {
		for _, r := range list {
			id := requestID(r)
			if item := byID[id]; item != nil {
				merged = append(merged, item)
				delete(byID, id)
			}
		}
	}
	patch["requests"] = merged
}

func acceptedPolicies(asset bson.M, ids []string) bool {
	if asset["policiesEnabled"] != true {
		return true
	}
	accepted := util.DistinctIDs(ids)
	policies, _ := asset["policies"].(bson.A)
	for _, v := range policies {
		if row, ok := v.(bson.M); ok && row["required"] != false && !slices.Contains(accepted, requestID(row)) {
			return false
		}
	}
	return true
}

func withinBorrowWindow(ctx context.Context, db *mongo.Database, b bson.M) (bool, error) {
	window, err := borrowWindow(ctx, db, text(b, "eventId"), text(b, "subEventId"))
	if err != nil || window == nil {
		return false, err
	}
	start, end := util.SortableDate(text(b, "startAtIso")), util.SortableDate(text(b, "endAtIso"))
	from, to := util.SortableDate(inputText(window.StartAtISO)), util.SortableDate(inputText(window.EndAtISO))
	return start != 0 && end != 0 && from != 0 && to != 0 && from/60000 <= start/60000 && start/60000 < end/60000 && end/60000 <= to/60000, nil
}

func sameRequest(a, b bson.M) bool {
	if a == nil || b == nil {
		return a == nil && b == nil
	}
	for _, key := range []string{"userId", "name", "initials", "gender", "status", "note", "requestKind", "requestedAtIso"} {
		if text(a, key) != text(b, key) {
			return false
		}
	}
	left, _ := a["booking"].(bson.M)
	right, _ := b["booking"].(bson.M)
	return reflect.DeepEqual(requestBooking(left), requestBooking(right))
}

type requestPolicies struct {
	db           *mongo.Database
	user, asset  bson.M
	full, manage bool
}

func (p requestPolicies) allows(ctx context.Context, previous, next bson.M) (bool, error) {
	borrow := func(row bson.M) bool { return row != nil && requestKind(text(row, "requestKind")) == "borrow" }
	if !borrow(previous) && !borrow(next) {
		return p.full, nil
	}
	id, actor := text(p.asset, "assetId"), text(p.user, "userId")
	allowed := func(key, uid string) (bool, error) {
		if uid == "" {
			return false, nil
		}
		return policy.Allows(ctx, p.db, "asset.borrow."+key, actor, uid, id, map[string]bool{"actorCanManageAsset": p.manage})
	}
	priorUser, uid := text(previous, "userId"), text(next, "userId")
	if previous != nil && next != nil && !p.full && priorUser != uid {
		return false, nil
	}
	if next == nil || previous != nil && deletedRequest(next) {
		if deletedRequest(previous) {
			return false, nil
		}
		if text(previous, "status") != "accepted" {
			if ok, err := allowed("reject", priorUser); err != nil || ok {
				return ok, err
			}
		}
		return allowed("cancel", priorUser)
	}
	b, _ := next["booking"].(bson.M)
	if uid == "" || deletedRequest(previous) || deletedRequest(next) || !acceptedPolicies(p.asset, accounts.ProfileStrings(b["acceptedPolicyIds"])) {
		return false, nil
	}
	accepted := text(next, "status") == "accepted"
	if text(previous, "status") == "accepted" {
		return accepted && p.full, nil
	}
	if accepted {
		if ok, err := allowed("approve", uid); err != nil || !ok || previous != nil {
			return ok, err
		}
	} else {
		if actor != uid {
			return false, nil
		}
		if ok, err := access.EventMemberAllowed(ctx, p.db, "asset.borrow.request", text(b, "eventId"), p.user); err != nil || !ok {
			return ok, err
		}
	}
	return withinBorrowWindow(ctx, p.db, b)
}

func allowRequestChanges(ctx context.Context, db *mongo.Database, user, before, patch bson.M, full bool) (bool, error) {
	if before == nil {
		return full, nil
	}
	prior, after := requestsByID(assetRequests(before)), requestsByID(assetRequests(patch))
	var rules *requestPolicies
	for _, rows := range []map[string]bson.M{after, prior} {
		for id := range rows {
			old, next := prior[id], after[id]
			if sameRequest(old, next) {
				continue
			}
			if rules == nil {
				actor := text(user, "userId")
				audience, err := loadAssetAudience(ctx, db, []bson.M{before}, actor)
				if err != nil {
					return false, err
				}
				rules = &requestPolicies{db, user, before, full, audience.canManage(before, actor)}
			}
			if ok, err := rules.allows(ctx, old, next); err != nil || !ok {
				return ok, err
			}
			delete(prior, id)
		}
	}
	return full || rules != nil, nil
}

func requestPayments(ctx context.Context, db *mongo.Database, before, patch bson.M, deferred string) (payments.AssetPayments, int) {
	policy := func(row bson.M) any { p, _ := row["pricing"].(bson.M); return p["cancellationPolicy"] }
	newPolicy, oldPolicy := policy(before), policy(before)
	if _, ok := patch["pricing"]; ok {
		newPolicy = policy(patch)
	}
	if before["pricing"] == nil {
		oldPolicy = newPolicy
	}
	id := text(before, "assetId")
	if id == "" {
		id = text(patch, "assetId")
	}
	var changes payments.AssetPayments
	prior := requestsByID(assetRequests(before))
	if deferred != "" {
		delete(prior, deferred)
	}
	for _, next := range assetRequests(patch) {
		if deletedRequest(next) {
			continue
		}
		key := requestID(next)
		old := prior[key]
		if deletedRequest(old) {
			old = nil
		}
		if code := changes.Prepare(ctx, db, id, old, next, oldPolicy, newPolicy); code != 200 {
			return nil, code
		}
		delete(prior, key)
	}
	for _, old := range prior {
		if deletedRequest(old) {
			continue
		}
		if code := changes.Prepare(ctx, db, id, old, nil, oldPolicy, newPolicy); code != 200 {
			return nil, code
		}
	}
	return changes, 200
}
