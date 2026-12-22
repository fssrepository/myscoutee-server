package service

import (
	"context"
	"errors"
	"log"
	"math"
	"os"
	"regexp"
	"strconv"
	"strings"
	"sync/atomic"
	"time"

	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/mapper"
	"github.com/fssrepository/myscoutee-server/go/domain/registry"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

var batchID = regexp.MustCompile("^batch_[0-9a-f]{32}$")
var measuring atomic.Bool

type ReportKind uint8

const (
	MeasurementReports ReportKind = iota
	RevenueReports
)

func (kind ReportKind) collection() string {
	if kind == RevenueReports {
		return revenueCollection
	}
	return mauCollection
}

func ensureReportIndexes(ctx context.Context, db *mongo.Database) error {
	for coll, prefix := range map[string]string{mauCollection: "qmau_outbox_", revenueCollection: "revenue_outbox_"} {
		_, err := db.Collection(coll).Indexes().CreateMany(ctx, []mongo.IndexModel{
			{Keys: bson.D{{Key: "deploymentId", Value: 1}, {Key: "period", Value: 1}, {Key: "revision", Value: 1}}, Options: options.Index().SetName(prefix + "deployment_period_revision").SetUnique(true)},
			{Keys: bson.D{{Key: "deploymentId", Value: 1}, {Key: "status", Value: 1}, {Key: "nextRetryAt", Value: 1}, {Key: "period", Value: 1}, {Key: "revision", Value: 1}}, Options: options.Index().SetName(prefix + "delivery")},
			{Keys: bson.D{{Key: "idempotencyKey", Value: 1}}, Options: options.Index().SetName(prefix + "idempotency").SetUnique(true)},
		})
		if err != nil {
			return err
		}
	}
	_, err := db.Collection(linkCollection).Indexes().CreateMany(ctx, []mongo.IndexModel{
		{Keys: bson.D{{Key: "deploymentId", Value: 1}, {Key: "localUserId", Value: 1}}, Options: options.Index().SetName("global_identity_link_deployment_user").SetUnique(true)},
		{Keys: bson.D{{Key: "deploymentId", Value: 1}, {Key: "status", Value: 1}, {Key: "keyVersion", Value: 1}, {Key: "localUserId", Value: 1}}, Options: options.Index().SetName("global_identity_link_presence")},
	})
	if err != nil {
		return err
	}
	_, err = db.Collection(presenceCollection).Indexes().CreateMany(ctx, []mongo.IndexModel{
		{Keys: bson.D{{Key: "deploymentId", Value: 1}, {Key: "period", Value: 1}, {Key: "revision", Value: 1}, {Key: "chunkIndex", Value: 1}}, Options: options.Index().SetName("global_identity_presence_deployment_period_revision_chunk").SetUnique(true)},
		{Keys: bson.D{{Key: "deploymentId", Value: 1}, {Key: "status", Value: 1}, {Key: "nextRetryAt", Value: 1}, {Key: "period", Value: 1}, {Key: "revision", Value: 1}, {Key: "chunkIndex", Value: 1}}, Options: options.Index().SetName("global_identity_presence_delivery")},
		{Keys: bson.D{{Key: "idempotencyKey", Value: 1}}, Options: options.Index().SetName("global_identity_presence_idempotency").SetUnique(true)},
	})
	return err
}

func reportLong(item bson.M, key string) int64 {
	switch v := item[key].(type) {
	case int32:
		return int64(v)
	case int64:
		return v
	case int:
		return int64(v)
	}
	return -1
}
func validReport(n *registry.Network, item bson.M) bool {
	revision := reportLong(item, "revision")
	prev := mapper.Text(item, "supersedesBatchId")
	switch item["status"] {
	case "PENDING", "ACCEPTED", "BLOCKED":
	default:
		return false
	}
	return reportLong(item, "schemaVersion") == 1 && item["registryScope"] == n.Scope() && item["deploymentId"] == n.DeploymentID() && mapper.Text(item, "idempotencyKey") != "" &&
		(revision == 1 && prev == "" || revision > 1 && batchID.MatchString(prev))
}

func (s OperatorRegistry) saveReport(ctx context.Context, coll string, item bson.M) error {
	version := reportLong(item, "version")
	if version < 0 || version == math.MaxInt64 {
		return registry.ErrState
	}
	item["version"] = version + 1
	r, err := s.DB.Collection(coll).ReplaceOne(ctx, bson.M{"_id": item["_id"], "deploymentId": item["deploymentId"], "version": version}, item)
	if err != nil {
		item["version"] = version
		return err
	}
	if r.MatchedCount != 1 {
		item["version"] = version
		return mongo.ErrNoDocuments
	}
	return nil
}

func reportDTO(kind ReportKind, item bson.M) bson.M {
	data := fields(item, "period", "revision", "rulesetVersion", "status", "attemptCount", "nextRetryAt", "acceptedAt", "createdAt", "updatedAt")
	data["id"] = item["_id"]
	f, b := nested(item, "lastFailure"), nested(item, "acceptedResponse")
	data["failureCode"], data["failureMessage"] = f["code"], f["message"]
	if kind == RevenueReports {
		data["failureRetryable"], data["failedAt"], data["acceptedBatchId"] = f["retryable"], f["at"], b["batchId"]
		data["supersedesBatchId"], data["commissionRateBasisPoints"], data["payloadHash"] = mapper.Text(item, "supersedesBatchId"), item["commissionRateBasisPoints"], item["payloadHash"]
		data["currencies"] = revenueCurrencyDTOs(item)
		return data
	}
	data["batchId"] = b["batchId"]
	for _, k := range []string{"windowStart", "windowEnd", "qualifiedMauCount", "actionCount"} {
		data[k] = item[k]
	}
	return data
}

func (s OperatorRegistry) Reports(ctx context.Context, kind ReportKind, status, pageRaw, sizeRaw string) (bson.M, int) {
	number := func(v string, fallback int64) int64 {
		if v == "" {
			return fallback
		}
		i, e := strconv.ParseInt(v, 10, 32)
		if e != nil {
			return -1
		}
		return i
	}
	page, size := number(pageRaw, 0), number(sizeRaw, 25)
	if page < 0 || kind == RevenueReports && page > 1000000 || size < 1 || size > 100 {
		return nil, 400
	}
	n, code := s.reporting(ctx)
	if code != "" {
		if kind == RevenueReports && reportNotReady(code) == "BLOCKED" {
			return nil, 503
		}
		return nil, 409
	}
	defer n.Close()
	filter := bson.M{"deploymentId": n.DeploymentID()}
	switch status = strings.ToUpper(strings.TrimSpace(status)); status {
	case "":
	case "PENDING", "ACCEPTED", "BLOCKED":
		filter["status"] = status
	default:
		return nil, 400
	}
	c := s.DB.Collection(kind.collection())
	total, err := c.CountDocuments(ctx, filter)
	if err != nil {
		return nil, 503
	}
	items := []bson.M{}
	offset := page * size
	if offset < total {
		// The deployment/period/revision key is unique. Only return the requested
		// tail of the bounded index range for the existing numbered page contract.
		pipeline := mongo.Pipeline{
			{{Key: "$match", Value: filter}},
			{{Key: "$sort", Value: bson.D{{Key: "period", Value: -1}, {Key: "revision", Value: -1}}}},
			{{Key: "$limit", Value: offset + size}},
		}
		if offset > 0 {
			pipeline = append(pipeline, bson.D{{Key: "$group", Value: bson.M{"_id": nil, "items": bson.M{"$lastN": bson.M{"input": "$$ROOT", "n": min(size, total-offset)}}}}},
				bson.D{{Key: "$unwind", Value: "$items"}}, bson.D{{Key: "$replaceWith", Value: "$items"}})
		}
		cur, err := c.Aggregate(ctx, pipeline)
		if err != nil {
			return nil, 503
		}
		defer cur.Close(ctx)
		for cur.Next(ctx) {
			var item bson.M
			if cur.Decode(&item) != nil {
				return nil, 503
			}
			items = append(items, reportDTO(kind, item))
		}
		if cur.Err() != nil {
			return nil, 503
		}
	}
	return bson.M{"items": items, "page": page, "size": size, "totalElements": total, "totalPages": (total + size - 1) / size}, 200
}

func (s OperatorRegistry) Requeue(ctx context.Context, kind ReportKind, raw string) (bson.M, int) {
	n, code := s.reporting(ctx)
	if code != "" {
		if kind == RevenueReports && reportNotReady(code) == "BLOCKED" {
			return nil, 503
		}
		return nil, 409
	}
	defer n.Close()
	raw = strings.TrimSpace(raw)
	id, err := bson.ObjectIDFromHex(raw)
	if err != nil || raw != id.Hex() {
		return nil, 400
	}
	var item bson.M
	err = s.DB.Collection(kind.collection()).FindOne(ctx, bson.M{"_id": id, "deploymentId": n.DeploymentID()}).Decode(&item)
	if errors.Is(err, mongo.ErrNoDocuments) {
		return nil, 404
	}
	if err != nil {
		return nil, 503
	}
	if item["status"] != "BLOCKED" {
		return nil, 409
	}
	if kind == RevenueReports {
		if _, err := revenueRequest(n, item); err != nil {
			return nil, 409
		}
	} else if _, err := measurementRequest(n, item); err != nil {
		return nil, 409
	}
	item["status"] = "PENDING"
	delete(item, "nextRetryAt")
	item["updatedAt"] = util.ISO(time.Now())
	if s.saveReport(ctx, kind.collection(), item) != nil {
		return nil, 409
	}
	return reportDTO(kind, item), 200
}

type syncTotals struct {
	materialized, submitted, accepted int
	pending, blocked                  int64
}

func (s OperatorRegistry) syncStatus(state, code string, t syncTotals) bson.M {
	key := "operator.reporting." + strings.ToLower(code)
	if code == "MEASUREMENT_SYNCHRONIZATION_FAILED" {
		key = "operator.measurements.error.synchronize"
	}
	return bson.M{"state": state, "code": code, "message": s.Labels.RequestMessage(s.Accept, key), "materialized": t.materialized, "submitted": t.submitted, "accepted": t.accepted, "pending": t.pending, "blocked": t.blocked, "synchronizedAt": util.ISO(time.Now())}
}

func reportNotReady(code string) string {
	switch code {
	case "REGISTRY_EVIDENCE_INVALID":
		return "BLOCKED"
	case "REGISTRY_READ_FAILED":
		return "ERROR"
	}
	return "DORMANT"
}
func (s OperatorRegistry) SynchronizeMeasurements(ctx context.Context, force bool) bson.M {
	var totals syncTotals
	if !measuring.CompareAndSwap(false, true) {
		return s.syncStatus("BUSY", "SYNCHRONIZATION_RUNNING", totals)
	}
	defer measuring.Store(false)
	n, code := s.reporting(ctx)
	if code != "" {
		return s.syncStatus(reportNotReady(code), code, totals)
	}
	defer n.Close()
	fail := func() bson.M { return s.syncStatus("ERROR", "MEASUREMENT_SYNCHRONIZATION_FAILED", syncTotals{}) }
	failed := false
	for range 2 {
		inserted, err := s.materializeMeasurements(ctx, n, time.Now())
		if err != nil {
			return fail()
		}
		totals.materialized += inserted
		previous := totals.accepted
		err = s.pendingReports(ctx, n, mauCollection, force, 16, func(item bson.M) error {
			totals.submitted++
			if err := s.deliverMeasurement(ctx, n, item); err != nil {
				failed = true
				return s.measurementFailure(ctx, n, item, err)
			}
			totals.accepted++
			return nil
		})
		if err != nil {
			return fail()
		}
		if totals.accepted == previous {
			break
		}
	}
	if err := s.countReports(ctx, n, mauCollection, &totals); err != nil {
		return fail()
	}
	if totals.blocked > 0 {
		return s.syncStatus("BLOCKED", "MEASUREMENT_REPORT_BLOCKED", totals)
	}
	if failed {
		return s.syncStatus("ERROR", "MEASUREMENT_DELIVERY_RETRY_SCHEDULED", totals)
	}
	return s.syncStatus("READY", "SYNCHRONIZED", totals)
}

func (s OperatorRegistry) pendingReports(ctx context.Context, n *registry.Network, coll string, force bool, limit int, deliver func(bson.M) error) error {
	cur, err := s.DB.Collection(coll).Find(ctx, bson.M{"deploymentId": n.DeploymentID(), "status": "PENDING"}, options.Find().SetSort(bson.D{{Key: "period", Value: 1}, {Key: "revision", Value: 1}}).SetBatchSize(int32(min(limit, 100))))
	if err != nil {
		return err
	}
	defer cur.Close(ctx)
	var candidates []bson.M
	now := time.Now()
	for len(candidates) < limit && cur.Next(ctx) {
		var item bson.M
		if err := cur.Decode(&item); err != nil {
			return err
		}
		if !force {
			if at, e := time.Parse(time.RFC3339Nano, mapper.Text(item, "nextRetryAt")); e == nil && at.After(now) {
				continue
			}
		}
		candidates = append(candidates, item)
	}
	if err := cur.Err(); err != nil {
		return err
	}
	for _, item := range candidates {
		if err := deliver(item); err != nil {
			return err
		}
	}
	return nil
}

func (s OperatorRegistry) countReports(ctx context.Context, n *registry.Network, coll string, t *syncTotals) error {
	c := s.DB.Collection(coll)
	var err error
	t.pending, err = c.CountDocuments(ctx, bson.M{"deploymentId": n.DeploymentID(), "status": "PENDING"})
	if err == nil {
		t.blocked, err = c.CountDocuments(ctx, bson.M{"deploymentId": n.DeploymentID(), "status": "BLOCKED"})
	}
	return err
}
func retryDelay(base time.Duration, attempt int64) time.Duration {
	if base <= 0 {
		base = time.Minute
	}
	const cap = 24 * time.Hour
	times := 1 << min(10, max(0, attempt-1))
	return min(base, cap/time.Duration(times)) * time.Duration(times)
}
func retryableStatus(status int) bool {
	return status == 0 || status == 408 || status == 425 || status == 429 || status >= 500
}

func (s OperatorRegistry) measurementFailure(ctx context.Context, n *registry.Network, item bson.M, err error) error {
	var stored bson.M
	if e := s.DB.Collection(mauCollection).FindOne(ctx, bson.M{"_id": item["_id"], "deploymentId": n.DeploymentID()}).Decode(&stored); e != nil {
		return e
	}
	if stored["status"] != "PENDING" || reportLong(stored, "version") != reportLong(item, "version") {
		return nil
	}
	retry := false
	code := "INVALID_QMAU_RECEIPT"
	if http, ok := errors.AsType[*registry.HTTPError](err); ok {
		retry = retryableStatus(http.Status)
		code = http.Code
		if code == "" {
			code = "MEASUREMENT_REJECTED"
		}
	} else if !errors.Is(err, registry.ErrProtocol) && !errors.Is(err, registry.ErrState) {
		retry = true
		code = "MEASUREMENT_PERSISTENCE_RETRY"
	}
	return s.recordReportFailure(ctx, n, mauCollection, stored, code, retry)
}
func (s OperatorRegistry) recordReportFailure(ctx context.Context, n *registry.Network, coll string, stored bson.M, code string, retry bool) error {
	label := "operator.reporting.rejected"
	if retry {
		label = "operator.reporting.retry"
	}
	message, _ := s.Labels.Message("en", label)
	now := time.Now()
	stored["lastFailure"] = bson.M{"code": code, "message": message, "at": util.ISO(now), "retryable": retry}
	stored["updatedAt"] = util.ISO(now)
	if retry {
		stored["nextRetryAt"] = util.ISO(now.Add(retryDelay(n.Config.RetryDelay, reportLong(stored, "attemptCount"))))
	} else {
		stored["status"] = "BLOCKED"
		delete(stored, "nextRetryAt")
	}
	return s.saveReport(ctx, coll, stored)
}

func (s OperatorRegistry) StartReports(ctx context.Context) {
	if s.Config.Demo {
		return
	}
	s.schedule(ctx, "MEASUREMENT", 90000, OperatorRegistry.SynchronizeMeasurements)
	s.schedule(ctx, "REVENUE", 60000, OperatorRegistry.SynchronizeRevenue)
}
func (s OperatorRegistry) schedule(ctx context.Context, topic string, initialMs int64, sync func(OperatorRegistry, context.Context, bool) bson.M) {
	scheduleReport(ctx, topic+"_REPORTER", initialMs, 3600000, func() {
		run := s
		run.Labels = s.Labels.Messages(ctx, "en")
		status := sync(run, ctx, false)
		if status["state"] == "BLOCKED" || status["state"] == "ERROR" {
			log.Printf("%s %s: %s", topic, status["state"], status["code"])
		}
	})
}
func scheduleReport(ctx context.Context, topic string, initialMs, intervalMs int64, run func()) {
	delay := func(name string, defaultMs int64) time.Duration {
		v, e := strconv.ParseInt(os.Getenv("OPERATOR_"+topic+"_"+name+"_MS"), 10, 64)
		if e != nil || v < 0 || name == "DELAY" && v == 0 {
			v = defaultMs
		}
		return time.Duration(v) * time.Millisecond
	}
	initial, interval := delay("INITIAL_DELAY", initialMs), delay("DELAY", intervalMs)
	go func() {
		timer := time.NewTimer(initial)
		defer timer.Stop()
		for {
			select {
			case <-ctx.Done():
				return
			case <-timer.C:
				run()
				timer.Reset(interval)
			}
		}
	}()
}
