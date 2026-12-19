package service

import (
	"context"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"log"
	"strconv"
	"strings"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/security/crypto"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/mapper"
	p "github.com/fssrepository/myscoutee-registry/registry/protocol"
	"github.com/fssrepository/myscoutee-server/go/domain/registry"
	"github.com/fssrepository/myscoutee-server/go/domain/registry/config"
)

const linkCollection = "globalIdentityLinkStates"
const evidenceDomain = "myscoutee-global-identity-consent-evidence-v1"

func identityDigest(fields ...string) (string, error) {
	message, err := crypto.Canonical(false, fields...)
	if err != nil {
		return "", err
	}
	return p.Digest(message), nil
}
func evidenceHash(e bson.M, nonce string) (string, error) {
	version := reportLong(e, "revisionVersion")
	if version < 1 || nonce == "" {
		return "", registry.ErrState
	}
	return identityDigest(evidenceDomain, mapper.Text(e, "revisionId"), strconv.FormatInt(version, 10), mapper.Text(e, "acceptedAtIso"), nonce)
}
func (s OperatorRegistry) validateEvidence(ctx context.Context, d bson.M, user string) error {
	nonce, expected := mapper.Text(d, "consentEvidenceNonce"), mapper.Text(d, "consentEvidenceCommitment")
	if d["consentEvidence"] == nil {
		// Old links used the protocol version. Interrupted 1.5.2 links need the exact original acceptance.
		if h, err := identityDigest(evidenceDomain, mapper.Text(d, "consentVersion"), mapper.Text(d, "verifiedAt"), nonce); err == nil && h == expected {
			return nil
		}
		consent, err := (accounts.Consents{DB: s.DB}).Latest(ctx, user)
		if err != nil || consent == nil || consent.RevisionVersion == nil {
			return registry.ErrState
		}
		d["consentEvidence"] = bson.M{"revisionId": consent.RevisionID, "revisionVersion": *consent.RevisionVersion, "acceptedAtIso": consent.AcceptedAtISO}
	}
	hash, err := evidenceHash(nested(d, "consentEvidence"), nonce)
	if err != nil || hash != expected {
		return registry.ErrState
	}
	return nil
}

func (s OperatorRegistry) validateLink(ctx context.Context, n *registry.Network, d bson.M, user string) error {
	if reportLong(d, "schemaVersion") != 1 || d["registryScope"] != n.Scope() || d["deploymentId"] != n.DeploymentID() || user == "" || d["localUserId"] != user {
		return registry.ErrState
	}
	if d["purgeRequested"] == true {
		if _, err := crypto.UTCTimestamp(mapper.Text(d, "purgeRequestedAt")); err != nil {
			return registry.ErrState
		}
		if at := mapper.Text(d, "purgedAt"); at != "" {
			if _, err := crypto.UTCTimestamp(at); err != nil || !strings.HasPrefix(user, "gitomb_") || d["purgeTombstoneId"] != nil || !registry.ValidIdentityToken(mapper.Text(d, "purgeUnlinkIdempotencyKey")) {
				return registry.ErrState
			}
		} else if !registry.ValidIdentityToken(mapper.Text(d, "purgeTombstoneId")) {
			return registry.ErrState
		}
	}
	if d["status"] == "PENDING" {
		if nested(d, "pendingOperation")["action"] != p.GlobalIdentityActionLink {
			return registry.ErrState
		}
		return nil
	}
	if (d["status"] != "ACTIVE" && d["status"] != "UNLINKED") || !registry.ValidIdentityToken(mapper.Text(d, "linkId")) || reportLong(d, "keyVersion") < 1 || d["suite"] != p.GlobalIdentityVOPRFSuite || d["consentVersion"] != p.GlobalIdentityConsentVersion || !crypto.ValidHash(mapper.Text(d, "networkIdentityCommitment")) {
		return registry.ErrState
	}
	if _, err := crypto.UTCTimestamp(mapper.Text(d, "verifiedAt")); err != nil {
		return registry.ErrState
	}
	for _, key := range []string{"activeFromPeriod", "inactiveFromPeriod"} {
		period := mapper.Text(d, key)
		if key == "inactiveFromPeriod" && period == "" {
			continue
		}
		if _, err := time.Parse("2006-01", period); err != nil {
			return registry.ErrState
		}
	}
	if err := s.validateEvidence(ctx, d, user); err != nil {
		return err
	}
	if d["acceptedResponse"] != nil {
		receipt := nested(d, "acceptedResponse")
		r := readIdentityMutationResponse(receipt)
		if _, ok := receipt["duplicate"].(bool); !ok || !registry.ValidIdentityToken(mapper.Text(d, "lastOperationIdempotencyKey")) || d["linkId"] != r.Link.LinkID || reportLong(d, "latestEventIndex") != r.Event.EventIndex || d["latestEventHash"] != r.Event.EventHash || d["status"] != r.Link.Status {
			return registry.ErrState
		}
		return n.VerifyIdentityReceipt(r, r.Event.Action)
	}
	return nil
}

func identityRequest(n *registry.Network, d, o bson.M) (p.GlobalIdentityLinkRequest, p.GlobalIdentityLinkActionRequest, string) {
	link := p.GlobalIdentityLinkRequest{ProtocolVersion: p.Version, RegistryScope: n.Scope(), DeploymentID: n.DeploymentID(), IdempotencyKey: mapper.Text(o, "idempotencyKey"), KeyVersion: reportLong(o, "keyVersion"), Suite: mapper.Text(o, "suite"), NetworkIdentityCommitment: mapper.Text(o, "networkIdentityCommitment"), ConsentVersion: mapper.Text(o, "consentVersion"), ConsentEvidenceCommitment: mapper.Text(o, "consentEvidenceCommitment"), VerifiedAt: mapper.Text(o, "verifiedAt"), EffectivePeriod: mapper.Text(o, "effectivePeriod"), PayloadHash: mapper.Text(o, "payloadHash")}
	change := p.GlobalIdentityLinkActionRequest{ProtocolVersion: p.Version, RegistryScope: n.Scope(), DeploymentID: n.DeploymentID(), IdempotencyKey: link.IdempotencyKey, Action: mapper.Text(o, "action"), LinkID: mapper.Text(d, "linkId"), EffectivePeriod: link.EffectivePeriod, ReasonCommitment: mapper.Text(o, "reasonCommitment"), PayloadHash: link.PayloadHash}
	if change.Action == p.GlobalIdentityActionLink {
		return link, change, p.Digest(p.GlobalIdentityLinkPayload(link))
	}
	if change.Action == p.GlobalIdentityActionCorrect {
		change.ReplacementKeyVersion = link.KeyVersion
		change.ReplacementSuite = link.Suite
		change.ReplacementCommitment = link.NetworkIdentityCommitment
		change.ConsentVersion = link.ConsentVersion
		change.ConsentEvidenceCommitment = link.ConsentEvidenceCommitment
		change.VerifiedAt = link.VerifiedAt
	}
	return link, change, p.Digest(p.GlobalIdentityLinkActionPayload(change))
}

func scrubIdentity(d bson.M, stamp string) {
	d["localUserId"] = d["purgeTombstoneId"]
	delete(d, "purgeTombstoneId")
	d["purgeUnlinkIdempotencyKey"] = d["lastOperationIdempotencyKey"]
	d["purgedAt"] = stamp
	d["updatedAt"] = stamp
}

// A queued operation is durable before the registry sees it. Retrying never re-blinds the identity.
func (s OperatorRegistry) completeIdentity(ctx context.Context, n *registry.Network, d bson.M) error {
	o := nested(d, "pendingOperation")
	q, a, hash := identityRequest(n, d, o)
	initial, unlink := a.Action == p.GlobalIdentityActionLink, a.Action == p.GlobalIdentityActionUnlink
	if _, err := time.Parse("2006-01", q.EffectivePeriod); err != nil || hash != q.PayloadHash || !registry.ValidIdentityToken(q.IdempotencyKey) || !initial && (!unlink && a.Action != p.GlobalIdentityActionCorrect || d["status"] != "ACTIVE" || !crypto.ValidHash(a.ReasonCommitment)) {
		return registry.ErrState
	}
	source, status := o, "ACTIVE"
	if unlink {
		source, status = d, "UNLINKED"
	} else {
		if _, err := crypto.UTCTimestamp(q.VerifiedAt); err != nil || q.KeyVersion <= 0 || q.Suite != p.GlobalIdentityVOPRFSuite || q.ConsentVersion != p.GlobalIdentityConsentVersion || !crypto.ValidHash(q.NetworkIdentityCommitment) {
			return registry.ErrState
		}
		if err := s.validateEvidence(ctx, o, mapper.Text(d, "localUserId")); err != nil {
			return err
		}
	}
	r, err := n.MutateIdentity(ctx, a.Action, q, a)
	if err != nil {
		return err
	}
	link := r.Link
	if link.Status != status || r.Event.Period != q.EffectivePeriod || initial && link.ActiveFromPeriod != q.EffectivePeriod || !initial && (link.LinkID != a.LinkID || link.ActiveFromPeriod != d["activeFromPeriod"]) || unlink && link.InactiveFromPeriod != q.EffectivePeriod || !unlink && link.InactiveFromPeriod != "" ||
		link.KeyVersion != reportLong(source, "keyVersion") || link.Suite != source["suite"] || link.ConsentVersion != source["consentVersion"] || link.VerifiedAt != source["verifiedAt"] {
		return registry.ErrProtocol
	}
	if !unlink {
		for _, field := range []string{"keyVersion", "suite", "networkIdentityCommitment", "consentVersion", "consentEvidenceCommitment", "consentEvidenceNonce", "consentEvidence", "verifiedAt"} {
			if value := o[field]; value != nil {
				d[field] = value
			} else {
				delete(d, field)
			}
		}
	}
	for k, v := range storeIdentityLink(link) {
		if k != "deploymentId" {
			d[k] = v
		}
	}
	if link.InactiveFromPeriod == "" {
		delete(d, "inactiveFromPeriod")
	}
	d["acceptedResponse"] = storeIdentityMutationResponse(r)
	d["lastOperationIdempotencyKey"] = q.IdempotencyKey
	delete(d, "pendingOperation")
	stamp := util.ISO(time.Now())
	d["updatedAt"] = stamp
	if unlink && d["purgeRequested"] == true {
		scrubIdentity(d, stamp)
	}
	return s.saveReport(ctx, linkCollection, d)
}

func (s OperatorRegistry) queueIdentity(ctx context.Context, n *registry.Network, d, o bson.M, reason string) error {
	if reason != "" {
		digest, err := identityDigest("myscoutee-global-identity-reason-v1", reason, mapper.Text(o, "createdAt"), registry.IdentityToken("reason_"))
		if err != nil {
			return err
		}
		o["reasonCommitment"] = digest
	}
	_, _, o["payloadHash"] = identityRequest(n, d, o)
	d["pendingOperation"] = o
	d["updatedAt"] = o["createdAt"]
	if d["version"] == nil {
		d["version"] = int64(0)
		if _, err := s.DB.Collection(linkCollection).InsertOne(ctx, d); err != nil {
			return err
		}
	} else if err := s.saveReport(ctx, linkCollection, d); err != nil {
		return err
	}
	return s.completeIdentity(ctx, n, d)
}

func (s OperatorRegistry) resumeIdentity(ctx context.Context, n *registry.Network, d bson.M) error {
	if err := s.validateLink(ctx, n, d, mapper.Text(d, "localUserId")); err != nil {
		return err
	}
	if d["pendingOperation"] != nil {
		if err := s.completeIdentity(ctx, n, d); err != nil {
			return err
		}
	}
	if d["purgeRequested"] != true || d["purgedAt"] != nil {
		return nil
	}
	now := time.Now().UTC()
	if d["status"] == "ACTIVE" {
		return s.queueIdentity(ctx, n, d, bson.M{"action": p.GlobalIdentityActionUnlink, "idempotencyKey": registry.IdentityToken("giunlink_"), "effectivePeriod": now.Format("2006-01"), "createdAt": util.ISO(now)}, "ACCOUNT_PURGED")
	}
	scrubIdentity(d, util.ISO(now))
	return s.saveReport(ctx, linkCollection, d)
}

// Preserve the unlink intent even when the external registry is unavailable.
func PreparePurgeUnlink(ctx context.Context, db *mongo.Database, user string, demo bool) error {
	c := db.Collection(linkCollection)
	state, err := store.One[bson.M](c.FindOne(ctx, bson.M{"localUserId": user}, options.FindOne().SetSort(bson.D{{Key: "updatedAt", Value: -1}})))
	if err != nil || state == nil {
		return err
	}
	s := OperatorRegistry{DB: db, Config: config.Load(demo)}
	d := *state
	if d["purgeRequested"] != true {
		stamp := util.ISO(time.Now())
		d["purgeRequested"] = true
		d["purgeRequestedAt"] = stamp
		d["purgeTombstoneId"] = registry.IdentityToken("gitomb_")
		d["updatedAt"] = stamp
		if err := s.saveReport(ctx, linkCollection, d); err != nil {
			return err
		}
	}
	if n, _ := s.reporting(ctx); n != nil {
		defer n.Close()
		_ = s.resumeIdentity(ctx, n, d)
	}
	return nil
}

func (s OperatorRegistry) retryIdentityLinks(ctx context.Context, n *registry.Network) error {
	c := s.DB.Collection(linkCollection)
	// Pending operations first. The second query excludes them so a failed submission
	// is never retried twice in the same pass.
	for _, q := range []bson.M{{"pendingOperation": bson.M{"$ne": nil}}, {"purgeRequested": true, "purgedAt": nil, "pendingOperation": nil}} {
		q["deploymentId"] = n.DeploymentID()
		cur, err := c.Find(ctx, q, options.Find().SetSort(bson.D{{Key: "updatedAt", Value: 1}}))
		if err != nil {
			return err
		}
		for cur.Next(ctx) {
			var d bson.M
			if cur.Decode(&d) == nil {
				_ = s.resumeIdentity(ctx, n, d)
			}
		}
		cur.Close(ctx)
		if err := cur.Err(); err != nil {
			return err
		}
	}
	return nil
}

// Project only the account fields needed for blinding. Fetch the latest
// acceptances and the local links once per batch, not once per user.
func (s OperatorRegistry) prepareIdentityBatch(ctx context.Context, n *registry.Network, key *registry.IdentityKey, period string, ids []string) error {
	filter := bson.M{"userId": bson.M{"$in": ids}}
	profiles, err := store.Find[bson.M](ctx, s.DB.Collection("users"), filter, options.Find().SetProjection(bson.M{"userId": 1, "email": 1, "_id": 0}))
	if err != nil || len(profiles) == 0 {
		return err
	}
	cur, err := s.DB.Collection("privacyConsents").Aggregate(ctx, mongo.Pipeline{
		{{Key: "$match", Value: filter}},
		{{Key: "$sort", Value: bson.D{{Key: "userId", Value: 1}, {Key: "updatedAtIso", Value: -1}}}},
		{{Key: "$group", Value: bson.M{"_id": "$userId", "revisionId": bson.M{"$first": "$revisionId"}, "revisionVersion": bson.M{"$first": "$revisionVersion"}, "acceptedAtIso": bson.M{"$first": "$acceptedAtIso"}}}},
	})
	if err != nil {
		return err
	}
	defer cur.Close(ctx)
	evidence := make(map[string]bson.M, len(profiles))
	for cur.Next(ctx) {
		var e bson.M
		if err := cur.Decode(&e); err != nil {
			return err
		}
		user := mapper.Text(e, "_id")
		delete(e, "_id")
		evidence[user] = e
	}
	if err := cur.Err(); err != nil {
		return err
	}
	rows, err := store.Find[bson.M](ctx, s.DB.Collection(linkCollection), bson.M{"deploymentId": n.DeploymentID(), "localUserId": bson.M{"$in": ids}})
	if err != nil {
		return err
	}
	states := make(map[string]bson.M, len(rows))
	for _, d := range rows {
		states[mapper.Text(d, "localUserId")] = d
	}
	for _, u := range profiles {
		user := mapper.Text(u, "userId")
		e := evidence[user]
		if user == "" || mapper.Text(e, "revisionId") == "" || reportLong(e, "revisionVersion") < 1 || mapper.Text(e, "acceptedAtIso") == "" {
			return registry.ErrState
		}
		email, err := registry.NormalizeEmail(mapper.Text(u, "email"))
		if err != nil {
			return err
		}
		if err := s.linkIdentity(ctx, n, key, period, user, email, e, states[user]); err != nil {
			return err
		}
	}
	return nil
}
func (s OperatorRegistry) linkIdentity(ctx context.Context, n *registry.Network, key *registry.IdentityKey, period, user, email string, evidence, d bson.M) error {
	if d != nil {
		if err := s.validateLink(ctx, n, d, user); err != nil {
			return err
		}
		if d["purgeRequested"] == true {
			return registry.ErrState
		}
		if d["pendingOperation"] != nil {
			return s.completeIdentity(ctx, n, d)
		}
		if d["status"] == "ACTIVE" && reportLong(d, "keyVersion") == key.Version {
			return nil
		}
	}
	commitment, err := n.EvaluateIdentity(ctx, key, email)
	if err != nil {
		return err
	}
	stamp := util.ISO(time.Now())
	if d == nil {
		d = bson.M{"_id": bson.NewObjectID(), "schemaVersion": int32(1), "localUserId": user, "deploymentId": n.DeploymentID(), "registryScope": n.Scope(), "status": "PENDING", "createdAt": stamp}
	}
	o := bson.M{"keyVersion": key.Version, "suite": p.GlobalIdentityVOPRFSuite, "networkIdentityCommitment": commitment, "effectivePeriod": period, "createdAt": stamp}
	if d["status"] == "ACTIVE" {
		o["action"] = p.GlobalIdentityActionCorrect
		o["idempotencyKey"] = registry.IdentityToken("gicorrect_")
		for _, field := range []string{"consentVersion", "consentEvidenceCommitment", "consentEvidenceNonce", "consentEvidence", "verifiedAt"} {
			if d[field] != nil {
				o[field] = d[field]
			}
		}
		return s.queueIdentity(ctx, n, d, o, "KEY_ROTATION")
	}
	o["action"] = p.GlobalIdentityActionLink
	o["idempotencyKey"] = registry.IdentityToken("gilink_")
	o["verifiedAt"] = stamp
	o["consentVersion"] = p.GlobalIdentityConsentVersion
	o["consentEvidence"] = evidence
	nonce := registry.IdentityToken("consent_")
	o["consentEvidenceNonce"] = nonce
	o["consentEvidenceCommitment"], err = evidenceHash(evidence, nonce)
	if err != nil {
		return err
	}
	return s.queueIdentity(ctx, n, d, o, "")
}

func (s OperatorRegistry) prepareIdentityLinks(ctx context.Context, n *registry.Network, key *registry.IdentityKey, period string, users []string) error {
	seen := make(map[string]bool, len(users))
	ids := make([]string, 0, 1024)
	for _, user := range users {
		if seen[user] {
			continue
		}
		seen[user] = true
		ids = append(ids, user)
		if len(ids) == 1024 {
			if err := s.prepareIdentityBatch(ctx, n, key, period, ids); err != nil {
				return err
			}
			ids = ids[:0]
		}
	}
	if len(ids) > 0 {
		return s.prepareIdentityBatch(ctx, n, key, period, ids)
	}
	return nil
}

func StartIdentityJobs(ctx context.Context, real, demo *mongo.Database) {
	services := []OperatorRegistry{{DB: real, Config: config.Load(false)}, {DB: demo, Config: config.Load(true)}}
	scheduleReport(ctx, "GLOBAL_IDENTITY_REPORTER", 120000, 3600000, func() {
		for _, s := range services {
			if n, _ := s.reporting(ctx); n != nil {
				if err := s.synchronizePresence(ctx, n, false); err != nil && ctx.Err() == nil {
					log.Print("Global identity presence synchronization failed. The outbox will be retried.")
				}
				n.Close()
			}
		}
	})
	scheduleReport(ctx, "GLOBAL_IDENTITY_LINK_RETRY", 90000, 300000, func() {
		for _, s := range services {
			if n, _ := s.reporting(ctx); n != nil {
				_ = s.retryIdentityLinks(ctx, n)
				n.Close()
			}
		}
	})
}
