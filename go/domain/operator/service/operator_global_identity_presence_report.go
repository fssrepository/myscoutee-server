package service

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/security/crypto"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/mapper"
	p "github.com/fssrepository/myscoutee-registry/registry/protocol"
	"github.com/fssrepository/myscoutee-server/go/domain/registry"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"regexp"
	"slices"
	"sort"
	"strconv"
	"time"
)

const (
	presenceCollection  = "globalIdentityPresenceChunkOutbox"
	presenceSize        = 512
	maxPresenceChunks   = 4096
	maxPresenceAttempts = 4096
	presenceMismatch    = "GLOBAL_IDENTITY_QMAU_EVIDENCE_MISMATCH"
	presenceCapacity    = "GLOBAL_IDENTITY_PRESENCE_CAPACITY_EXCEEDED"
	presenceSuperseded  = "GLOBAL_IDENTITY_SUPERSEDED_BEFORE_PRESENCE"
)

var submissionID = regexp.MustCompile("^gipsub_[0-9a-f]{32}$")

// Stream the sorted multiset. Duplicate hashes represent distinct local accounts.
func presenceSetHash(ids []string) string {
	h := sha256.New()
	h.Write([]byte("myscoutee-registry-global-identity-presence-set-v1\n" + strconv.Itoa(len(ids)) + "\n"))
	for _, id := range ids {
		h.Write([]byte(id))
		h.Write([]byte{'\n'})
	}
	return "sha256:" + hex.EncodeToString(h.Sum(nil))
}
func presenceStrings(value any) ([]string, error) {
	switch v := value.(type) {
	case []string:
		return v, nil
	case bson.A:
		out := make([]string, len(v))
		for i, x := range v {
			var ok bool
			out[i], ok = x.(string)
			if !ok {
				return nil, registry.ErrState
			}
		}
		return out, nil
	}
	return nil, registry.ErrState
}
func presenceRequest(d bson.M) (p.GlobalIdentityPresenceBatchRequest, error) {
	q := p.GlobalIdentityPresenceBatchRequest{ProtocolVersion: p.Version, RegistryScope: mapper.Text(d, "registryScope"), DeploymentID: mapper.Text(d, "deploymentId"), SubmissionID: mapper.Text(d, "submissionId"), Period: mapper.Text(d, "period"), Revision: reportLong(d, "revision"), SupersedesBatchID: mapper.Text(d, "supersedesBatchId"), ReportedQMAUCount: reportLong(d, "reportedQmauCount"), KeyVersion: reportLong(d, "keyVersion"), Suite: mapper.Text(d, "suite"), ChunkIndex: reportLong(d, "chunkIndex"), ChunkCount: reportLong(d, "chunkCount"), TotalCommitmentCount: reportLong(d, "totalCommitmentCount"), CommitmentSetHash: mapper.Text(d, "commitmentSetHash"), IdempotencyKey: mapper.Text(d, "idempotencyKey"), PayloadHash: mapper.Text(d, "payloadHash")}
	var err error
	q.Commitments, err = presenceStrings(d["networkIdentityCommitments"])
	return q, err
}
func presenceRequestHash(q p.GlobalIdentityPresenceBatchRequest, timestamp, nonce string) string {
	return p.Digest(p.CanonicalRequest("POST", p.GlobalIdentityPresenceBatchPath, p.Version, q.RegistryScope, q.DeploymentID, timestamp, nonce, q.IdempotencyKey, q.PayloadHash))
}
func presenceHashes(d bson.M, q p.GlobalIdentityPresenceBatchRequest) ([]string, error) {
	var hashes []string
	if d["signedRequestHashes"] != nil {
		var err error
		hashes, err = presenceStrings(d["signedRequestHashes"])
		if err != nil || len(hashes) > maxPresenceAttempts {
			return nil, registry.ErrState
		}
	}
	seen := make(map[string]bool, len(hashes))
	for _, h := range hashes {
		if seen[h] || !crypto.ValidHash(h) {
			return nil, registry.ErrState
		}
		seen[h] = true
	}
	attempts := reportLong(d, "attemptCount")
	a := nested(d, "lastAttempt")
	if attempts < 0 || (attempts == 0) != (a == nil) {
		return nil, registry.ErrState
	}
	if a != nil {
		ts, nonce := mapper.Text(a, "timestamp"), mapper.Text(a, "nonce")
		if _, err := crypto.UTCTimestamp(ts); err != nil || !registry.ValidIdentityToken(nonce) || mapper.Text(a, "signature") == "" {
			return nil, registry.ErrState
		}
		if h := presenceRequestHash(q, ts, nonce); !seen[h] {
			hashes = append(hashes, h)
		}
	}
	if len(hashes) > maxPresenceAttempts || int64(len(hashes)) > attempts {
		return nil, registry.ErrState
	}
	return hashes, nil
}

func validatePresence(n *registry.Network, d, source bson.M) (p.GlobalIdentityPresenceBatchRequest, error) {
	q, err := presenceRequest(d)
	id, ok := source["_id"].(bson.ObjectID)
	size := int64(len(q.Commitments))
	if err != nil || !ok || reportLong(d, "schemaVersion") != 2 || d["qmauReportId"] != id.Hex() || d["qmauCommitmentHash"] != source["commitmentHash"] || q.Period != source["period"] || q.Revision != reportLong(source, "revision") || q.ReportedQMAUCount != reportLong(source, "qualifiedMauCount") || q.RegistryScope != n.Scope() || q.DeploymentID != n.DeploymentID() ||
		q.Suite != p.GlobalIdentityVOPRFSuite || q.KeyVersion <= 0 || !submissionID.MatchString(q.SubmissionID) || q.ChunkIndex < 0 || q.ChunkCount <= q.ChunkIndex || q.ChunkCount > maxPresenceChunks || q.TotalCommitmentCount < size || q.TotalCommitmentCount > q.ReportedQMAUCount || size > 4096 || d["materializationComplete"] != false && size > presenceSize ||
		!crypto.ValidHash(q.CommitmentSetHash) || !registry.ValidIdentityToken(q.IdempotencyKey) || q.SupersedesBatchID != "" && !batchID.MatchString(q.SupersedesBatchID) || !sort.StringsAreSorted(q.Commitments) {
		return q, registry.ErrState
	}
	for _, h := range q.Commitments {
		if !crypto.ValidHash(h) {
			return q, registry.ErrState
		}
	}
	hashes, err := presenceHashes(d, q)
	if err != nil || q.PayloadHash != p.Digest(p.GlobalIdentityPresenceBatchPayload(q)) {
		return q, registry.ErrState
	}
	if d["materializationComplete"] == false {
		failure := nested(d, "lastFailure")
		if d["status"] != "BLOCKED" || reportLong(d, "attemptCount") != 0 || d["nextRetryAt"] != nil || failure["retryable"] != false || !slices.Contains([]string{presenceMismatch, presenceSuperseded, presenceCapacity}, mapper.Text(failure, "code")) {
			return q, registry.ErrState
		}
	}
	switch d["status"] {
	case "ACCEPTED":
		receipt := nested(d, "acceptedResponse")
		r := readIdentityPresenceBatchResponse(receipt)
		_, dup := receipt["duplicate"].(bool)
		_, complete := receipt["complete"].(bool)
		if !dup || !complete || d["acceptedAt"] != r.AcceptedAt {
			return q, registry.ErrState
		}
		return q, n.VerifyPresence(q, hashes, r)
	case "PENDING", "BLOCKED":
		if d["acceptedResponse"] != nil || d["acceptedAt"] != nil {
			return q, registry.ErrState
		}
	default:
		return q, registry.ErrState
	}
	return q, nil
}

type presenceRevision struct {
	items                            []bson.M
	ready, started, final, skippable bool
	batch                            string
}

func inspectPresence(n *registry.Network, rows []bson.M, source bson.M) (*presenceRevision, error) {
	if len(rows) == 0 {
		return nil, registry.ErrState
	}
	first := rows[0]
	structural := reportLong(first, "chunkCount") == int64(len(rows))
	materialized, accepted, skippable := true, true, true
	var ids []string
	v := &presenceRevision{items: rows}
	for i, d := range rows {
		q, err := validatePresence(n, d, source)
		if err != nil {
			return nil, err
		}
		if q.ChunkIndex != int64(i) || d["submissionId"] != first["submissionId"] || reportLong(first, "keyVersion") != q.KeyVersion || d["commitmentSetHash"] != first["commitmentSetHash"] || reportLong(first, "chunkCount") != q.ChunkCount || reportLong(first, "totalCommitmentCount") != q.TotalCommitmentCount || mapper.Text(first, "supersedesBatchId") != q.SupersedesBatchID {
			structural = false
		}
		if d["materializationComplete"] == false {
			materialized = false
		}
		if reportLong(d, "attemptCount") > 0 {
			v.started = true
		}
		if nested(d, "lastFailure")["code"] == presenceSuperseded {
			skippable = false
		}
		if d["status"] != "ACCEPTED" {
			accepted = false
		} else if !accepted {
			return nil, registry.ErrState
		}
		ids = append(ids, q.Commitments...)
		if b := nested(d, "acceptedResponse"); b["complete"] == true {
			if !accepted || !structural || !materialized || i != len(rows)-1 {
				return nil, registry.ErrState
			}
			v.batch = mapper.Text(b, "batchId")
			v.final = true
		}
	}
	v.ready = structural && materialized
	if v.ready && (int64(len(ids)) != reportLong(first, "totalCommitmentCount") || !sort.StringsAreSorted(ids) || presenceSetHash(ids) != first["commitmentSetHash"]) {
		return nil, registry.ErrState
	}
	v.skippable = !materialized && !v.started && skippable
	return v, nil
}

func (s OperatorRegistry) presenceCommitments(ctx context.Context, n *registry.Network, key *registry.IdentityKey, period string, users []string) ([]string, error) {
	if err := s.prepareIdentityLinks(ctx, n, key, period, users); err != nil {
		return nil, err
	}
	ids := make([]string, 0, len(users))
	for part := range slices.Chunk(users, 512) {
		filter := bson.M{"deploymentId": n.DeploymentID(), "localUserId": bson.M{"$in": part}, "status": "ACTIVE", "keyVersion": key.Version, "suite": p.GlobalIdentityVOPRFSuite, "activeFromPeriod": bson.M{"$lte": period}, "$or": bson.A{bson.M{"inactiveFromPeriod": nil}, bson.M{"inactiveFromPeriod": ""}, bson.M{"inactiveFromPeriod": bson.M{"$gt": period}}}}
		rows, err := store.Find[bson.M](ctx, s.DB.Collection(linkCollection), filter, options.Find().SetProjection(bson.M{"networkIdentityCommitment": 1, "_id": 0}))
		if err != nil {
			return nil, err
		}
		for _, d := range rows {
			h := mapper.Text(d, "networkIdentityCommitment")
			if !crypto.ValidHash(h) {
				return nil, registry.ErrState
			}
			ids = append(ids, h)
		}
	}
	if len(ids) != len(users) {
		return nil, registry.ErrState
	}
	sort.Strings(ids)
	return ids, nil
}
func blockPresence(d bson.M, code, stamp string) {
	d["materializationComplete"] = false
	d["status"] = "BLOCKED"
	d["lastFailure"] = bson.M{"code": code, "at": stamp, "retryable": false}
	d["updatedAt"] = stamp
	delete(d, "nextRetryAt")
}
func (s OperatorRegistry) materializePresence(ctx context.Context, n *registry.Network, key *registry.IdentityKey, src bson.M, previous string, old *presenceRevision) (*presenceRevision, error) {
	if old != nil && old.started {
		return old, nil
	}
	month := mapper.Text(src, "period")
	snapshot, err := CalculateQualifiedMAU(ctx, s.DB, month, true)
	if err != nil {
		return nil, err
	}
	rev := reportLong(src, "revision")
	evidence := mapper.Text(src, "commitmentHash")
	count := reportLong(src, "qualifiedMauCount")
	fields := []string{"presence-submission", n.Scope(), n.DeploymentID(), month, strconv.FormatInt(rev, 10), evidence, strconv.FormatInt(key.Version, 10), p.GlobalIdentityVOPRFSuite}
	ids := []string{}
	failure := ""
	switch {
	case snapshot.CommitmentHash != evidence || snapshot.QualifiedMAUCount != count:
		failure = presenceMismatch
		fields = []string{"presence-mismatch", n.DeploymentID(), month, strconv.FormatInt(rev, 10), evidence}
	case len(snapshot.QualifiedUserIDs) > presenceSize*maxPresenceChunks:
		failure = presenceCapacity
		fields[0] = "presence-capacity-exceeded"
	default:
		ids, err = s.presenceCommitments(ctx, n, key, month, snapshot.QualifiedUserIDs)
		if err != nil {
			return nil, err
		}
	}
	manifest := presenceSetHash(ids)
	if failure == "" {
		fields = append(fields, manifest)
	}
	hash, err := identityDigest(fields...)
	if err != nil {
		return nil, err
	}
	submission := "gipsub_" + hash[7:39]
	pieces := max(1, (len(ids)+presenceSize-1)/presenceSize)
	existing := map[int64]bson.M{}
	if old != nil {
		for _, d := range old.items {
			existing[reportLong(d, "chunkIndex")] = d
		}
	}
	rows := make([]bson.M, 0, pieces)
	stamp := util.ISO(time.Now())
	source, ok := src["_id"].(bson.ObjectID)
	if !ok {
		return nil, registry.ErrState
	}
	for i := range pieces {
		stable, err := identityDigest("presence-chunk", n.Scope(), n.DeploymentID(), submission, strconv.Itoa(i))
		if err != nil {
			return nil, err
		}
		id, err := bson.ObjectIDFromHex(stable[7:31])
		if err != nil {
			return nil, err
		}
		d := bson.M{"_id": id, "schemaVersion": int32(2), "registryScope": n.Scope(), "deploymentId": n.DeploymentID(), "qmauReportId": source.Hex(), "qmauCommitmentHash": evidence, "period": month, "revision": rev, "reportedQmauCount": count, "keyVersion": key.Version, "suite": p.GlobalIdentityVOPRFSuite, "submissionId": submission, "chunkIndex": int32(i), "chunkCount": int32(pieces), "totalCommitmentCount": int64(len(ids)), "commitmentSetHash": manifest, "networkIdentityCommitments": ids[i*presenceSize : min((i+1)*presenceSize, len(ids))], "materializationComplete": true, "idempotencyKey": "gipresencechunk_" + stable[7:55], "status": "PENDING", "attemptCount": int32(0), "signedRequestHashes": []string{}, "createdAt": stamp, "updatedAt": stamp}
		if previous != "" {
			d["supersedesBatchId"] = previous
		}
		q, err := presenceRequest(d)
		if err != nil {
			return nil, err
		}
		d["payloadHash"] = p.Digest(p.GlobalIdentityPresenceBatchPayload(q))
		if failure != "" {
			blockPresence(d, failure, stamp)
		}
		if saved := existing[int64(i)]; saved != nil {
			d["_id"], d["version"], d["createdAt"] = saved["_id"], saved["version"], saved["createdAt"]
			delete(existing, int64(i))
			if saved["payloadHash"] == d["payloadHash"] && nested(saved, "lastFailure")["code"] == failure && saved["materializationComplete"] == d["materializationComplete"] {
				d = saved
			} else if err := s.saveReport(ctx, presenceCollection, d); err != nil {
				return nil, err
			}
		} else {
			d["version"] = int64(0)
			if _, err := s.DB.Collection(presenceCollection).InsertOne(ctx, d); err != nil {
				return nil, err
			}
		}
		rows = append(rows, d)
	}
	for _, d := range existing {
		result, err := s.DB.Collection(presenceCollection).DeleteOne(ctx, bson.M{"_id": d["_id"], "deploymentId": n.DeploymentID(), "version": d["version"], "attemptCount": 0, "status": bson.M{"$ne": "ACCEPTED"}})
		if err != nil {
			return nil, err
		}
		if result.DeletedCount != 1 {
			return nil, registry.ErrState
		}
	}
	return inspectPresence(n, rows, src)
}

func (s OperatorRegistry) deliverPresence(ctx context.Context, n *registry.Network, d bson.M) error {
	q, err := presenceRequest(d)
	if err != nil {
		return err
	}
	hashes, err := presenceHashes(d, q)
	if err != nil || len(hashes) >= maxPresenceAttempts {
		return registry.ErrState
	}
	n.SignPresence(&q)
	hashes = append(hashes, presenceRequestHash(q, q.Timestamp, q.Nonce))
	d["signedRequestHashes"] = hashes
	d["lastAttempt"] = bson.M{"timestamp": q.Timestamp, "nonce": q.Nonce, "signature": q.Signature}
	d["attemptCount"] = int32(reportLong(d, "attemptCount") + 1)
	d["updatedAt"] = q.Timestamp
	if err := s.saveReport(ctx, presenceCollection, d); err != nil {
		return err
	}
	r, err := n.SubmitPresence(ctx, q)
	if err == nil {
		err = n.VerifyPresence(q, hashes, r)
	}
	if err != nil {
		return err
	}
	d["acceptedResponse"] = storeIdentityPresenceBatchResponse(r)
	d["acceptedAt"] = r.AcceptedAt
	d["status"] = "ACCEPTED"
	d["updatedAt"] = util.ISO(time.Now())
	delete(d, "lastFailure")
	delete(d, "nextRetryAt")
	return s.saveReport(ctx, presenceCollection, d)
}

func (s OperatorRegistry) presenceFailure(ctx context.Context, n *registry.Network, item bson.M, reason error) error {
	var d bson.M
	if err := s.DB.Collection(presenceCollection).FindOne(ctx, bson.M{"_id": item["_id"], "deploymentId": n.DeploymentID()}).Decode(&d); err != nil {
		return err
	}
	if d["status"] != "PENDING" || reportLong(d, "version") != reportLong(item, "version") {
		return nil
	}
	retry, code := false, "INVALID_GLOBAL_IDENTITY_PRESENCE_RECEIPT"
	if http, ok := errors.AsType[*registry.HTTPError](reason); ok {
		retry = retryableStatus(http.Status)
		code = http.Code
		if code == "" {
			code = "GLOBAL_IDENTITY_PRESENCE_REJECTED"
		}
	} else if !errors.Is(reason, registry.ErrState) && !errors.Is(reason, registry.ErrProtocol) {
		retry, code = true, "GLOBAL_IDENTITY_PRESENCE_PERSISTENCE_RETRY"
	}
	now := time.Now()
	d["updatedAt"] = util.ISO(now)
	d["lastFailure"] = bson.M{"at": d["updatedAt"], "code": code, "retryable": retry}
	if retry {
		minutes := min(1440, 1<<min(11, max(0, reportLong(d, "attemptCount")-1)))
		d["nextRetryAt"] = util.ISO(now.Add(time.Duration(minutes) * time.Minute))
	} else {
		d["status"] = "BLOCKED"
		delete(d, "nextRetryAt")
	}
	return s.saveReport(ctx, presenceCollection, d)
}

// Keep at most one month's private evidence in memory. Join against the already
// verified QMAU rows rather than reading the same source for every chunk.
func (s OperatorRegistry) synchronizePresence(ctx context.Context, n *registry.Network, force bool) error {
	key, err := n.CurrentIdentityKey(ctx)
	if err != nil {
		return err
	}
	order := bson.D{{Key: "period", Value: 1}, {Key: "revision", Value: 1}}
	accepted, err := store.Find[bson.M](ctx, s.DB.Collection(mauCollection), bson.M{"deploymentId": n.DeploymentID(), "status": "ACCEPTED"}, options.Find().SetSort(order))
	if err != nil {
		return err
	}
	for _, src := range accepted {
		if _, err := measurementRequest(n, src); err != nil {
			return err
		}
	}
	cur, err := s.DB.Collection(presenceCollection).Find(ctx, bson.M{"deploymentId": n.DeploymentID()}, options.Find().SetSort(append(order, bson.E{Key: "chunkIndex", Value: 1})).SetBatchSize(64))
	if err != nil {
		return err
	}
	defer cur.Close(ctx)
	var head bson.M
	advance := func() error {
		head = nil
		if cur.Next(ctx) {
			return cur.Decode(&head)
		}
		return cur.Err()
	}
	if err := advance(); err != nil {
		return err
	}
	budget := 16
	for len(accepted) > 0 {
		period := mapper.Text(accepted[0], "period")
		size := 1
		for size < len(accepted) && accepted[size]["period"] == period {
			size++
		}
		groups := map[int64][]bson.M{}
		for head != nil && mapper.Text(head, "period") <= period {
			if head["period"] != period {
				return registry.ErrState
			}
			rev := reportLong(head, "revision")
			groups[rev] = append(groups[rev], head)
			if err := advance(); err != nil {
				return err
			}
		}
		if err := s.presencePeriod(ctx, n, key, accepted[:size], groups, force, &budget); err != nil {
			return err
		}
		accepted = accepted[size:]
	}
	if head != nil {
		return registry.ErrState
	}
	return nil
}
func (s OperatorRegistry) presencePeriod(ctx context.Context, n *registry.Network, key *registry.IdentityKey, sources []bson.M, groups map[int64][]bson.M, force bool, budget *int) error {
	revisions := make(map[int64]*presenceRevision, len(groups))
	var latest *presenceRevision
	var finalized int64
	for _, src := range sources {
		rev := reportLong(src, "revision")
		if rows := groups[rev]; len(rows) > 0 {
			v, err := inspectPresence(n, rows, src)
			if err != nil {
				return err
			}
			revisions[rev] = v
			latest = v
			if v.final {
				finalized = rev
			}
		}
	}
	if len(groups) != len(revisions) {
		return registry.ErrState
	}
	for _, src := range sources {
		rev := reportLong(src, "revision")
		old := revisions[rev]
		previous := ""
		if old != nil {
			if finalized > rev || old.started || old.ready && reportLong(old.items[0], "keyVersion") == key.Version {
				continue
			}
			previous = mapper.Text(old.items[0], "supersedesBatchId")
		} else if latest != nil {
			if latest.final {
				previous = latest.batch
			} else if finalized == 0 && latest.skippable {
				for _, d := range latest.items {
					blockPresence(d, presenceSuperseded, util.ISO(time.Now()))
					if err := s.saveReport(ctx, presenceCollection, d); err != nil {
						return err
					}
				}
			} else {
				continue
			}
		}
		v, err := s.materializePresence(ctx, n, key, src, previous, old)
		if err != nil {
			return err
		}
		revisions[rev] = v
		latest = v
	}
	for _, src := range sources {
		v := revisions[reportLong(src, "revision")]
		if v == nil || !v.ready || v.final {
			continue
		}
		for _, d := range v.items {
			if *budget <= 0 {
				return nil
			}
			if d["status"] == "ACCEPTED" {
				continue
			}
			if d["status"] != "PENDING" {
				break
			}
			if at, err := time.Parse(time.RFC3339Nano, mapper.Text(d, "nextRetryAt")); !force && err == nil && at.After(time.Now()) {
				break
			}
			if err := s.deliverPresence(ctx, n, d); err != nil {
				if err := s.presenceFailure(ctx, n, d, err); err != nil {
					return err
				}
				break
			}
			(*budget)--
		}
	}
	return nil
}
