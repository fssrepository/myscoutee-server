package service

import (
	"context"
	"math"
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

const mauCollection = "qualifiedMauReportOutbox"

func measurementPayload(q p.BatchRequest) string {
	return p.Digest(p.QualifiedMAUPayload(q.Period, q.RulesetVersion, q.QualifiedMAUCount, q.CommitmentHash, q.Revision, q.SupersedesBatchID))
}

func measurementRequest(n *registry.Network, d bson.M) (p.BatchRequest, error) {
	q := p.BatchRequest{ProtocolVersion: p.Version, RegistryScope: n.Scope(), DeploymentID: n.DeploymentID(), IdempotencyKey: mapper.Text(d, "idempotencyKey"), Kind: p.QualifiedMAUKind, Period: mapper.Text(d, "period"), RulesetVersion: p.QualifiedMAURuleset, QualifiedMAUCount: reportLong(d, "qualifiedMauCount"), CommitmentHash: mapper.Text(d, "commitmentHash"), Revision: reportLong(d, "revision"), SupersedesBatchID: mapper.Text(d, "supersedesBatchId"), PayloadHash: mapper.Text(d, "payloadHash")}
	_, monthErr := time.Parse("2006-01", q.Period)
	_, startErr := crypto.UTCTimestamp(mapper.Text(d, "windowStart"))
	_, endErr := crypto.UTCTimestamp(mapper.Text(d, "windowEnd"))
	counts := nested(d, "actionCounts")
	if !validReport(n, d) || d["kind"] != q.Kind || d["rulesetVersion"] != q.RulesetVersion || q.QualifiedMAUCount < 0 || counts == nil ||
		monthErr != nil || startErr != nil || endErr != nil || !crypto.ValidHash(q.CommitmentHash) || measurementPayload(q) != q.PayloadHash {
		return q, registry.ErrProtocol
	}
	var total int64
	for key := range counts {
		switch key {
		case "rate", "message", "join", "book", "host", "verified-attendance":
		default:
			return q, registry.ErrProtocol
		}
		count := reportLong(counts, key)
		if count <= 0 || count > math.MaxInt64-total {
			return q, registry.ErrProtocol
		}
		total += count
	}
	if total != reportLong(d, "actionCount") {
		return q, registry.ErrProtocol
	}
	if d["status"] == "ACCEPTED" {
		b, err := readBatchResponse(nested(d, "acceptedResponse"))
		if err != nil {
			return q, err
		}
		return q, n.VerifyMAU(q, b)
	}
	return q, nil
}

func (s OperatorRegistry) materializeMeasurements(ctx context.Context, n *registry.Network, now time.Time) (int, error) {
	c := s.DB.Collection(mauCollection)
	cur, err := c.Find(ctx, bson.M{"deploymentId": n.DeploymentID()}, options.Find().SetSort(bson.D{{Key: "period", Value: 1}, {Key: "revision", Value: 1}}))
	if err != nil {
		return 0, err
	}
	defer cur.Close(ctx)
	latest := map[string]bson.M{}
	for cur.Next(ctx) {
		var item bson.M
		if err := cur.Decode(&item); err != nil {
			return 0, err
		}
		if _, err := measurementRequest(n, item); err != nil {
			return 0, err
		}
		latest[mapper.Text(item, "period")] = item
	}
	if err := cur.Err(); err != nil {
		return 0, err
	}
	month := time.Date(now.UTC().Year(), now.UTC().Month(), 1, 0, 0, 0, 0, time.UTC)
	inserted := 0
	for i := 6; i > 0; i-- {
		period := month.AddDate(0, -i, 0).Format("2006-01")
		previous := latest[period]
		if previous != nil && previous["status"] != "ACCEPTED" {
			continue
		}
		snapshot, err := CalculateQualifiedMAU(ctx, s.DB, period, false)
		if err != nil {
			return 0, err
		}
		revision := int64(1)
		supersedes := ""
		if previous != nil {
			if snapshot.QualifiedMAUCount == reportLong(previous, "qualifiedMauCount") && snapshot.ActionCount == reportLong(previous, "actionCount") && snapshot.CommitmentHash == previous["commitmentHash"] && snapshot.WindowStart == previous["windowStart"] && snapshot.WindowEnd == previous["windowEnd"] {
				continue
			}
			revision = reportLong(previous, "revision") + 1
			supersedes = mapper.Text(nested(previous, "acceptedResponse"), "batchId")
		}
		key := registry.MeasurementKey()
		stamp := util.ISO(now)
		counts := bson.M{}
		for action, count := range snapshot.ActionCounts {
			counts[action] = count
		}
		item := bson.M{"_id": bson.NewObjectID(), "version": int64(0), "schemaVersion": 1, "registryScope": n.Scope(), "deploymentId": n.DeploymentID(),
			"period": period, "windowStart": snapshot.WindowStart, "windowEnd": snapshot.WindowEnd, "revision": revision, "kind": p.QualifiedMAUKind, "rulesetVersion": p.QualifiedMAURuleset,
			"qualifiedMauCount": snapshot.QualifiedMAUCount, "actionCount": snapshot.ActionCount, "actionCounts": counts, "commitmentHash": snapshot.CommitmentHash,
			"payloadHash":    p.Digest(p.QualifiedMAUPayload(period, p.QualifiedMAURuleset, snapshot.QualifiedMAUCount, snapshot.CommitmentHash, revision, supersedes)),
			"idempotencyKey": key, "status": "PENDING", "attemptCount": 0, "createdAt": stamp, "updatedAt": stamp}
		if supersedes != "" {
			item["supersedesBatchId"] = supersedes
		}
		if _, err := measurementRequest(n, item); err != nil {
			return 0, err
		}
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

func (s OperatorRegistry) deliverMeasurement(ctx context.Context, n *registry.Network, item bson.M) error {
	q, err := measurementRequest(n, item)
	if err != nil {
		return err
	}
	n.SignMAU(&q)
	item["lastAttempt"] = bson.M{"nonce": q.Nonce, "timestamp": q.Timestamp, "payloadHash": q.PayloadHash, "signature": q.Signature}
	item["attemptCount"] = int32(max(0, reportLong(item, "attemptCount")) + 1)
	item["updatedAt"] = q.Timestamp
	if err := s.saveReport(ctx, mauCollection, item); err != nil {
		return err
	}
	b, err := n.SubmitMAU(ctx, q)
	if err != nil {
		return err
	}
	item["acceptedResponse"], item["acceptedAt"], item["status"] = storedBatchResponse(b), b.Receipt.AcceptedAt, "ACCEPTED"
	delete(item, "lastFailure")
	delete(item, "nextRetryAt")
	item["updatedAt"] = util.ISO(time.Now())
	return s.saveReport(ctx, mauCollection, item)
}

func storedBatchResponse(b p.BatchResponse) bson.M {
	r := b.Receipt
	return bson.M{"protocolVersion": b.ProtocolVersion,
		"registryScope":  b.RegistryScope,
		"batchId":        b.BatchID,
		"deploymentId":   b.DeploymentID,
		"idempotencyKey": b.IdempotencyKey,
		"duplicate":      b.Duplicate, "receipt": bson.M{"ledgerIndex": r.LedgerIndex,
			"entryHash":         r.EntryHash,
			"previousEntryHash": r.PreviousEntryHash,
			"batchHash":         r.BatchHash,
			"kind":              r.Kind,
			"period":            r.Period,
			"rulesetVersion":    r.RulesetVersion,
			"qualifiedMauCount": r.QualifiedMAUCount,
			"commitmentHash":    r.CommitmentHash,
			"revision":          r.Revision,
			"supersedesBatchId": r.SupersedesBatchID,
			"acceptedAt":        r.AcceptedAt,
			"checkpointDate":    r.CheckpointDate,
			"registryScope":     r.RegistryScope,
			"registryKeyId":     r.RegistryKeyID,
			"registryPublicKey": r.RegistryPublicKey,
			"signature":         r.Signature}}
}
func readBatchResponse(b bson.M) (p.BatchResponse, error) {
	r := nested(b, "receipt")
	duplicate, ok := b["duplicate"].(bool)
	if !ok || r == nil || r["qualifiedMauCount"] == nil {
		return p.BatchResponse{}, registry.ErrProtocol
	}
	return p.BatchResponse{ProtocolVersion: mapper.Text(b, "protocolVersion"),
		RegistryScope:  mapper.Text(b, "registryScope"),
		BatchID:        mapper.Text(b, "batchId"),
		DeploymentID:   mapper.Text(b, "deploymentId"),
		IdempotencyKey: mapper.Text(b, "idempotencyKey"), Duplicate: duplicate, Receipt: p.MAUReceipt{LedgerIndex: reportLong(r, "ledgerIndex"),
			EntryHash:         mapper.Text(r, "entryHash"),
			PreviousEntryHash: mapper.Text(r, "previousEntryHash"),
			BatchHash:         mapper.Text(r, "batchHash"),
			Kind:              mapper.Text(r, "kind"),
			Period:            mapper.Text(r, "period"),
			RulesetVersion:    mapper.Text(r, "rulesetVersion"),
			QualifiedMAUCount: reportLong(r, "qualifiedMauCount"),
			CommitmentHash:    mapper.Text(r, "commitmentHash"),
			Revision:          reportLong(r, "revision"),
			SupersedesBatchID: mapper.Text(r, "supersedesBatchId"),
			AcceptedAt:        mapper.Text(r, "acceptedAt"),
			CheckpointDate:    mapper.Text(r, "checkpointDate"),
			RegistryScope:     mapper.Text(r, "registryScope"),
			RegistryKeyID:     mapper.Text(r, "registryKeyId"),
			RegistryPublicKey: mapper.Text(r, "registryPublicKey"),
			Signature:         mapper.Text(r, "signature")}}, nil
}
