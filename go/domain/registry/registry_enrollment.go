package registry

import (
	"context"
	"crypto/ed25519"
	"time"

	"github.com/fssrepository/myscoutee-base/server/go/common/security/crypto"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	p "github.com/fssrepository/myscoutee-registry/registry/protocol"
	"github.com/fssrepository/myscoutee-server/go/domain/registry/config"
)

type Enrollment struct {
	DeploymentID, BatchID, AcceptedAt string
	LedgerIndex                       int64
	Duplicate                         bool
}

type trustedDeployment struct {
	state  *localState
	signer *Signer
	key    ed25519.PublicKey
	store  localStore
}

func (n *Signer) signedRequest(path, scope, id, key, hash string) (string, string, string) {
	stamp, nonce := util.ISO(time.Now()), randomToken("nonce_")
	return stamp, nonce, n.Sign(p.CanonicalRequest("POST", path, p.Version, scope, id, stamp, nonce, key, hash))
}

func (c *Client) register(ctx context.Context, s *localState, node *Signer) (registrationReceipt, error) {
	req := p.RegistrationRequest{ProtocolVersion: p.Version, RegistryScope: s.Scope, IdempotencyKey: s.RegistrationKey, KeyAlgorithm: p.KeyAlgorithmEd25519, PublicKey: node.PublicKey, SoftwareVersion: s.SoftwareVersion}
	req.PayloadHash = p.Digest(p.RegistrationPayload(req.KeyAlgorithm, req.PublicKey, req.SoftwareVersion))
	req.Timestamp, req.Nonce, req.Signature = node.signedRequest(p.RegistrationPath, s.Scope, s.Fingerprint, req.IdempotencyKey, req.PayloadHash)
	var out registrationReceipt
	err := c.request(ctx, p.RegistrationPath, req, &out)
	return out, err
}

func (s *localState) verifyRegistration(c config.Registry, r registrationReceipt) (ed25519.PublicKey, string, error) {
	_, err := crypto.UTCTimestamp(r.RegisteredAt)
	if err != nil || r.ProtocolVersion != p.Version || r.RegistryScope != s.Scope || !deploymentPattern.MatchString(r.DeploymentID) || r.PublicKeyFingerprint != s.Fingerprint {
		return nil, "", ErrState
	}
	key, der, err := p.ParsePublicKey(r.RegistryPublicKey)
	if err != nil || p.RegistryKeyID(der) != r.RegistryKeyID {
		return nil, "", ErrTrust
	}
	fp := p.PublicKeyFingerprint(der)
	if c.ExpectedFingerprint != "" && c.ExpectedFingerprint != fp || s.TrustedFingerprint != "" && s.TrustedFingerprint != fp ||
		c.ExpectedFingerprint == "" && s.TrustedFingerprint == "" && !c.TrustOnFirstUse {
		return nil, "", ErrTrust
	}
	msg := p.RegistrationReceipt(p.Version, s.Scope, r.DeploymentID, s.Fingerprint, r.RegisteredAt, r.RegistryKeyID)
	if ok, err := crypto.VerifyBase64(key, msg, r.ReceiptSignature); err != nil || !ok {
		return nil, "", ErrState
	}
	return key, fp, nil
}

func (s *localState) installationRequest() p.BatchRequest {
	q := p.BatchRequest{ProtocolVersion: p.Version, RegistryScope: s.Scope, DeploymentID: s.DeploymentID, IdempotencyKey: s.InstallationKey, Kind: p.InstallationTestKind, Period: s.Period, RulesetVersion: p.InstallationTestRuleset}
	q.CommitmentHash = p.Digest(p.InstallationTestCommitment(s.DeploymentID, s.InstallationKey))
	q.PayloadHash = p.Digest(p.BatchPayload(q.Kind, q.Period, q.RulesetVersion, 0, q.CommitmentHash))
	return q
}

func (d trustedDeployment) verifyInstallation(b *batchReceipt, q p.BatchRequest) error {
	s, r := d.state, b.Receipt
	reg := s.Registration.Receipt
	date, err := crypto.UTCTimestamp(r.AcceptedAt)
	if err != nil || date.UTC().Format(time.DateOnly) != r.CheckpointDate || b.ProtocolVersion != p.Version || b.RegistryScope != s.Scope ||
		!batchPattern.MatchString(b.BatchID) || b.DeploymentID != s.DeploymentID || b.IdempotencyKey != s.InstallationKey || r.RegistryScope != s.Scope ||
		r.LedgerIndex <= 0 || r.QualifiedMAUCount != 0 || r.Kind != q.Kind || r.RulesetVersion != q.RulesetVersion || r.Period != s.Period ||
		r.BatchHash != q.PayloadHash || !crypto.ValidHash(r.PreviousEntryHash) || r.RegistryKeyID != reg.RegistryKeyID || r.RegistryPublicKey != reg.RegistryPublicKey {
		return ErrState
	}
	entry := p.LedgerEntry{ProtocolVersion: p.Version, RegistryScope: s.Scope, LedgerIndex: r.LedgerIndex, EntryType: p.InstallationEntryType, DeploymentID: s.DeploymentID, BatchID: b.BatchID, Kind: r.Kind, Period: r.Period, RulesetVersion: r.RulesetVersion, QualifiedMAUCount: 0, BatchHash: r.BatchHash, PreviousEntryHash: r.PreviousEntryHash, AcceptedAt: r.AcceptedAt}
	if p.Digest(p.LedgerEntryMessage(entry)) != r.EntryHash {
		return ErrState
	}
	msg := p.MAUReceiptMessage(p.Version, s.Scope, b.BatchID, s.DeploymentID, r.LedgerIndex, r.EntryHash, r.PreviousEntryHash, r.BatchHash, r.Kind, r.Period, r.RulesetVersion, 0, r.AcceptedAt, r.CheckpointDate, r.RegistryKeyID)
	if ok, err := crypto.VerifyBase64(d.key, msg, r.Signature); err != nil || !ok {
		return ErrState
	}
	return nil
}

// Enrollment is resumed at the first missing signed receipt, even if a previous
// response was lost between remote acceptance and the local atomic write.
func (c *Client) Enroll(ctx context.Context, node *Signer, create bool) (*Enrollment, error) {
	if !c.Config.Confirmed || !p.IsRegistryScope(c.Config.Scope) {
		return nil, ErrState
	}
	store, err := openStore(c.Config.StateDir)
	if err != nil {
		return nil, err
	}
	s, err := store.load(c.Config, node, create)
	if err != nil {
		return nil, err
	}
	existing := s.Registration != nil
	var receipt registrationReceipt
	if existing {
		receipt = s.Registration.Receipt
	} else {
		receipt, err = c.register(ctx, s, node)
		if err != nil {
			return nil, err
		}
	}
	key, fp, err := s.verifyRegistration(c.Config, receipt)
	if err != nil {
		return nil, err
	}
	if !existing {
		s.Registration = &registrationState{Receipt: receipt}
		s.DeploymentID, s.TrustedFingerprint = receipt.DeploymentID, fp
		if err = store.save(s, true); err != nil {
			return nil, err
		}
	}
	d := trustedDeployment{s, node, key, store}
	q := s.installationRequest()
	b := s.Installation
	if b == nil {
		q.Timestamp, q.Nonce, q.Signature = node.signedRequest(p.BatchPath, s.Scope, s.DeploymentID, q.IdempotencyKey, q.PayloadHash)
		b = &batchReceipt{}
		if err = c.request(ctx, p.BatchPath, q, b); err != nil {
			return nil, err
		}
	}
	if err = d.verifyInstallation(b, q); err != nil {
		return nil, err
	}
	if err = store.installation(b, s.Installation != nil); err != nil {
		return nil, err
	}
	if s.Installation == nil {
		s.Installation = b
		if err = store.save(s, true); err != nil {
			return nil, err
		}
	}
	network := Network{c, d}
	if err = network.reconnect(ctx); err != nil {
		return nil, err
	}
	return &Enrollment{s.DeploymentID, b.BatchID, b.Receipt.AcceptedAt, b.Receipt.LedgerIndex, existing || receipt.Duplicate}, nil
}
