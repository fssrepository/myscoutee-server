package service

import (
	"context"
	"errors"
	"maps"
	"math"
	"regexp"
	"slices"
	"strconv"
	"strings"
	"sync/atomic"
	"time"

	"github.com/fssrepository/myscoutee-base/server/go/common/security/crypto"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/mapper"
	p "github.com/fssrepository/myscoutee-registry/registry/protocol"
	"github.com/fssrepository/myscoutee-server/go/domain/registry"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

const revenueCollection = "revenueReportOutbox"

var reportingRevenue atomic.Bool
var revenueToken = regexp.MustCompile("^[!-~]{8,128}$")

func revenueCurrencyDTOs(item bson.M) []bson.M {
	values, _ := item["currencies"].(bson.A)
	out := make([]bson.M, 0, len(values))
	for _, v := range values {
		d, _ := v.(bson.M)
		out = append(out, fields(d, "currencyCode", "fractionDigits", "capturedMinor", "refundedMinor", "netMinor", "commissionBasisMinor", "estimatedCommissionMinor", "paymentCount"))
	}
	return out
}
func dailyRows(d dailyAmounts) ([]p.RevenueCurrency, bson.A) {
	rows := make([]p.RevenueCurrency, 0, len(d))
	stored := make(bson.A, 0, len(d))
	for _, code := range slices.Sorted(maps.Keys(d)) {
		a := d[code]
		net := a.captured - a.refunded
		digits, _ := p.ISO4217FractionDigits(code)
		commission := p.RevenueCommissionMinor(net)
		rows = append(rows, p.RevenueCurrency{CurrencyCode: code, FractionDigits: digits, CapturedMinor: a.captured, RefundedMinor: a.refunded, NetMinor: net, CommissionBasisMinor: net, EstimatedCommissionMinor: commission, PaymentCount: a.count})
		stored = append(stored, bson.M{"currencyCode": code, "fractionDigits": int32(digits), "capturedMinor": a.captured, "refundedMinor": a.refunded, "netMinor": net, "commissionBasisMinor": net, "estimatedCommissionMinor": commission, "paymentCount": a.count})
	}
	return rows, stored
}

func revenueHash(period string, revision int64, prev string, rows []p.RevenueCurrency) string {
	return p.Digest(p.RevenuePayload(p.RevenueKind, period, revision, prev, p.RevenueRulesetVersion, p.RevenueCommissionBasisPoints, rows))
}

func revenueRequest(n *registry.Network, item bson.M) (p.RevenueBatchRequest, error) {
	q := p.RevenueBatchRequest{ProtocolVersion: p.Version, RegistryScope: n.Scope(), DeploymentID: n.DeploymentID(), IdempotencyKey: mapper.Text(item, "idempotencyKey"), Kind: p.RevenueKind, Period: mapper.Text(item, "period"), Revision: reportLong(item, "revision"), SupersedesBatchID: mapper.Text(item, "supersedesBatchId"), RulesetVersion: p.RevenueRulesetVersion, CommissionRateBasisPoints: p.RevenueCommissionBasisPoints, PayloadHash: mapper.Text(item, "payloadHash")}
	_, err := time.Parse(time.DateOnly, q.Period)
	rows, ok := item["currencies"].(bson.A)
	if !ok || len(rows) > p.MaximumRevenueCurrencyRows || err != nil || reportLong(item, "schemaVersion") != 1 || item["registryScope"] != n.Scope() || item["deploymentId"] != n.DeploymentID() ||
		item["kind"] != q.Kind || item["rulesetVersion"] != q.RulesetVersion || reportLong(item, "commissionRateBasisPoints") != q.CommissionRateBasisPoints ||
		!revenueToken.MatchString(q.IdempotencyKey) || q.Revision <= 0 || q.Revision == 1 && q.SupersedesBatchID != "" || q.Revision > 1 && !registry.RevenueBatchID.MatchString(q.SupersedesBatchID) {
		return q, registry.ErrProtocol
	}
	q.Currencies = make([]p.RevenueCurrency, 0, len(rows))
	prev := ""
	for _, v := range rows {
		row, _ := v.(bson.M)
		c := p.RevenueCurrency{CurrencyCode: mapper.Text(row, "currencyCode"), FractionDigits: reportLong(row, "fractionDigits"), CapturedMinor: reportLong(row, "capturedMinor"), RefundedMinor: reportLong(row, "refundedMinor"), NetMinor: reportLong(row, "netMinor"), CommissionBasisMinor: reportLong(row, "commissionBasisMinor"), EstimatedCommissionMinor: reportLong(row, "estimatedCommissionMinor"), PaymentCount: reportLong(row, "paymentCount")}
		digits, ok := p.ISO4217FractionDigits(c.CurrencyCode)
		if !ok || digits != c.FractionDigits || c.CurrencyCode <= prev || c.CapturedMinor < 0 || c.CapturedMinor > p.MaximumRevenueMinor || c.RefundedMinor < 0 || c.RefundedMinor > c.CapturedMinor ||
			c.NetMinor != c.CapturedMinor-c.RefundedMinor || c.CommissionBasisMinor != c.NetMinor || c.EstimatedCommissionMinor != p.RevenueCommissionMinor(c.NetMinor) || c.PaymentCount < 0 || c.PaymentCount > p.MaximumRevenuePaymentCount {
			return q, registry.ErrProtocol
		}
		q.Currencies = append(q.Currencies, c)
		prev = c.CurrencyCode
	}
	if revenueHash(q.Period, 1, "", q.Currencies) != item["aggregateHash"] || revenueHash(q.Period, q.Revision, q.SupersedesBatchID, q.Currencies) != q.PayloadHash {
		return q, registry.ErrProtocol
	}
	return q, nil
}

func (s OperatorRegistry) materializeRevenue(ctx context.Context, n *registry.Network, now time.Time) (int, error) {
	c := s.DB.Collection(revenueCollection)
	cur, err := c.Find(ctx, bson.M{"deploymentId": n.DeploymentID()}, options.Find().SetSort(bson.D{{Key: "period", Value: 1}, {Key: "revision", Value: 1}}).SetProjection(bson.M{"period": 1, "revision": 1, "aggregateHash": 1, "status": 1, "acceptedResponse.batchId": 1}))
	if err != nil {
		return 0, err
	}
	defer cur.Close(ctx)
	latest := map[string]bson.M{}
	today := now.UTC().Truncate(24 * time.Hour)
	yesterday := today.AddDate(0, 0, -1)
	start := yesterday
	for cur.Next(ctx) {
		var item bson.M
		if err := cur.Decode(&item); err != nil {
			return 0, err
		}
		period := mapper.Text(item, "period")
		day, e := time.Parse(time.DateOnly, period)
		if e != nil {
			continue
		}
		if day.Before(start) {
			start = day
		}
		latest[period] = item
	}
	if err := cur.Err(); err != nil {
		return 0, err
	}
	// One pass over candidates supplies both the catch-up boundary and daily totals.
	history, err := dailyHistory(ctx, s.DB, today.Format(time.DateOnly))
	if err != nil {
		return 0, err
	}
	for key := range history {
		if day, e := time.Parse(time.DateOnly, key); e == nil && day.Before(start) {
			start = day
		}
	}
	missing := 0
	for day := start; day.Before(today) && missing < 31; day = day.AddDate(0, 0, 1) {
		key := day.Format(time.DateOnly)
		if _, ok := latest[key]; !ok {
			latest[key] = nil
			missing++
		}
	}
	if key := yesterday.Format(time.DateOnly); latest[key] == nil {
		latest[key] = nil
	}
	inserted := 0
	for _, period := range slices.Sorted(maps.Keys(latest)) {
		previous := latest[period]
		if previous != nil && previous["status"] != "ACCEPTED" {
			continue
		}
		rows, stored := dailyRows(history[period])
		if len(rows) > p.MaximumRevenueCurrencyRows {
			return 0, registry.ErrProtocol
		}
		aggregate := revenueHash(period, 1, "", rows)
		revision := int64(1)
		supersedes := ""
		if previous != nil {
			if previous["aggregateHash"] == aggregate {
				continue
			}
			supersedes = mapper.Text(nested(previous, "acceptedResponse"), "batchId")
			if !registry.RevenueBatchID.MatchString(supersedes) {
				return 0, registry.ErrProtocol
			}
			revision = reportLong(previous, "revision") + 1
			if revision <= 1 {
				return 0, registry.ErrProtocol
			}
		}
		canonical, e := crypto.Canonical(false, "myscoutee-revenue-idempotency-v1", n.DeploymentID(), period, strconv.FormatInt(revision, 10))
		if e != nil {
			return 0, e
		}
		key := "revenue_" + strings.TrimPrefix(p.Digest(canonical), "sha256:")
		hash := aggregate
		if revision > 1 {
			hash = revenueHash(period, revision, supersedes, rows)
		}
		stamp := util.ISO(now)
		item := bson.M{"_id": bson.NewObjectID(), "version": int64(0), "schemaVersion": 1, "registryScope": n.Scope(), "deploymentId": n.DeploymentID(), "period": period, "revision": revision, "supersedesBatchId": supersedes, "kind": p.RevenueKind, "rulesetVersion": p.RevenueRulesetVersion, "commissionRateBasisPoints": int32(p.RevenueCommissionBasisPoints), "currencies": stored, "aggregateHash": aggregate, "payloadHash": hash, "idempotencyKey": key, "status": "PENDING", "attemptCount": 0, "createdAt": stamp, "updatedAt": stamp}
		if _, err := c.InsertOne(ctx, item); err != nil {
			if mongo.IsDuplicateKeyError(err) {
				continue
			}
			return 0, err
		}
		inserted++
	}
	return inserted, nil
}

func (s OperatorRegistry) deliverRevenue(ctx context.Context, n *registry.Network, item bson.M, t *syncTotals) error {
	failed := func(code string, retry bool) error {
		if retry {
			delete(item, "acceptedResponse")
			delete(item, "acceptedAt")
			item["status"] = "PENDING"
		}
		return s.recordReportFailure(ctx, n, revenueCollection, item, code, retry)
	}
	q, err := revenueRequest(n, item)
	if err != nil || reportLong(item, "attemptCount") >= math.MaxInt32 {
		return failed("INVALID_REVENUE_OUTBOX_ITEM", false)
	}
	n.SignRevenue(&q)
	item["lastAttempt"] = bson.M{"timestamp": q.Timestamp, "nonce": q.Nonce, "signature": q.Signature, "persistedAt": q.Timestamp}
	item["attemptCount"] = int32(max(0, reportLong(item, "attemptCount")) + 1)
	item["updatedAt"] = q.Timestamp
	delete(item, "lastFailure")
	delete(item, "nextRetryAt")
	if err := s.saveReport(ctx, revenueCollection, item); err != nil {
		return failed("REVENUE_ATTEMPT_NOT_PERSISTED", true)
	}
	t.submitted++
	b, err := n.SubmitRevenue(ctx, q)
	if http, ok := errors.AsType[*registry.HTTPError](err); ok {
		return failed(http.Code, retryableStatus(http.Status))
	}
	if err != nil {
		return failed("INVALID_REVENUE_RECEIPT", false)
	}
	item["acceptedResponse"], item["acceptedAt"], item["status"] = storedRevenueBatchResponse(b), b.Receipt.AcceptedAt, "ACCEPTED"
	item["updatedAt"] = util.ISO(time.Now())
	if err := s.saveReport(ctx, revenueCollection, item); err != nil {
		return failed("REVENUE_ACCEPTANCE_NOT_PERSISTED", true)
	}
	t.accepted++
	return nil
}

func (s OperatorRegistry) SynchronizeRevenue(ctx context.Context, force bool) bson.M {
	status := func(state, code string, t syncTotals) bson.M {
		result := s.syncStatus(state, code, t)
		result["synchronizedAtIso"] = result["synchronizedAt"]
		delete(result, "synchronizedAt")
		if code == "REVENUE_SYNCHRONIZED" {
			result["code"] = nil
		}
		return result
	}
	var t syncTotals
	if !reportingRevenue.CompareAndSwap(false, true) {
		return status("BUSY", "SYNCHRONIZATION_RUNNING", t)
	}
	defer reportingRevenue.Store(false)
	n, code := s.reporting(ctx)
	if code != "" {
		return status(reportNotReady(code), code, t)
	}
	defer n.Close()
	fail := func() bson.M { return status("ERROR", "REVENUE_SYNCHRONIZATION_FAILED", syncTotals{}) }
	for range 2 {
		inserted, err := s.materializeRevenue(ctx, n, time.Now())
		if err != nil {
			return fail()
		}
		t.materialized += inserted
		previous := t.accepted
		err = s.pendingReports(ctx, n, revenueCollection, force, math.MaxInt, func(item bson.M) error { return s.deliverRevenue(ctx, n, item, &t) })
		if err != nil {
			return fail()
		}
		if previous == t.accepted {
			break
		}
	}
	if s.countReports(ctx, n, revenueCollection, &t) != nil {
		return fail()
	}
	if t.blocked > 0 {
		return status("BLOCKED", "REVENUE_OUTBOX_BLOCKED", t)
	}
	if t.pending > 0 {
		return status("PENDING", "REVENUE_DELIVERY_PENDING", t)
	}
	return status("SYNCHRONIZED", "REVENUE_SYNCHRONIZED", t)
}

func storedRevenueBatchResponse(b p.RevenueBatchResponse) bson.M {
	r := b.Receipt
	return bson.M{"protocolVersion": b.ProtocolVersion,
		"registryScope":  b.RegistryScope,
		"batchId":        b.BatchID,
		"deploymentId":   b.DeploymentID,
		"idempotencyKey": b.IdempotencyKey,
		"duplicate":      b.Duplicate, "receipt": bson.M{"ledgerIndex": r.LedgerIndex,
			"entryHash":                 r.EntryHash,
			"previousEntryHash":         r.PreviousEntryHash,
			"batchHash":                 r.BatchHash,
			"kind":                      r.Kind,
			"period":                    r.Period,
			"revision":                  r.Revision,
			"supersedesBatchId":         r.SupersedesBatchID,
			"rulesetVersion":            r.RulesetVersion,
			"commissionRateBasisPoints": r.CommissionRateBasisPoints,
			"currencyCount":             r.CurrencyCount,
			"acceptedAt":                r.AcceptedAt,
			"checkpointDate":            r.CheckpointDate,
			"registryScope":             r.RegistryScope,
			"registryKeyId":             r.RegistryKeyID,
			"registryPublicKey":         r.RegistryPublicKey,
			"signature":                 r.Signature}}
}
