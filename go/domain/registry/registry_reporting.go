package registry

import (
	"context"
	"path/filepath"
	"time"

	"github.com/fssrepository/myscoutee-base/server/go/common/security/crypto"
	p "github.com/fssrepository/myscoutee-registry/registry/protocol"
)

// Check both copies without resuming enrollment or repairing a missing receipt.
func (n *Network) VerifyReporting(version, keyID, fingerprint, batchID string) error {
	b := n.state.Installation
	if version != p.Version || keyID != n.keyID() || fingerprint != n.state.Fingerprint || b == nil || batchID != b.BatchID {
		return ErrState
	}
	if err := n.verifyInstallation(b, n.state.installationRequest()); err != nil {
		return err
	}
	var saved batchReceipt
	ok, err := readStored(filepath.Join(n.store.dir, "receipts", "installation-test-"+b.BatchID+".json"), &saved)
	if err != nil || !ok || saved != *b {
		return ErrState
	}
	return nil
}

func MeasurementKey() string { return randomToken("qmau_") }

func (n *Network) SignMAU(q *p.BatchRequest) {
	q.Timestamp, q.Nonce, q.Signature = n.signer.signedRequest(p.BatchPath, n.state.Scope, n.DeploymentID(), q.IdempotencyKey, q.PayloadHash)
}

func (n *Network) SubmitMAU(ctx context.Context, q p.BatchRequest) (p.BatchResponse, error) {
	var response batchReceipt
	if err := n.request(ctx, p.BatchPath, q, &response); err != nil {
		return p.BatchResponse{}, err
	}
	return response.BatchResponse, n.VerifyMAU(q, response.BatchResponse)
}

func (n *Network) VerifyMAU(q p.BatchRequest, b p.BatchResponse) error {
	r := b.Receipt
	date, err := crypto.UTCTimestamp(r.AcceptedAt)
	if err != nil || date.UTC().Format(time.DateOnly) != r.CheckpointDate || b.ProtocolVersion != p.Version || b.RegistryScope != n.state.Scope ||
		!batchPattern.MatchString(b.BatchID) || b.DeploymentID != n.DeploymentID() || b.IdempotencyKey != q.IdempotencyKey || r.RegistryScope != n.state.Scope ||
		r.LedgerIndex <= 0 || r.QualifiedMAUCount != q.QualifiedMAUCount || r.Kind != p.QualifiedMAUKind || r.RulesetVersion != p.QualifiedMAURuleset || r.Period != q.Period ||
		r.CommitmentHash != q.CommitmentHash || r.Revision != q.Revision || r.SupersedesBatchID != q.SupersedesBatchID ||
		r.BatchHash != q.PayloadHash || !crypto.ValidHash(r.PreviousEntryHash) || r.RegistryKeyID != n.keyID() || r.RegistryPublicKey != n.state.Registration.Receipt.RegistryPublicKey {
		return ErrProtocol
	}
	entry := p.LedgerEntry{ProtocolVersion: p.Version, RegistryScope: n.state.Scope, LedgerIndex: r.LedgerIndex, EntryType: p.QualifiedMAUEntryType, DeploymentID: b.DeploymentID, BatchID: b.BatchID, Kind: r.Kind, Period: r.Period, RulesetVersion: r.RulesetVersion, QualifiedMAUCount: r.QualifiedMAUCount, BatchHash: r.BatchHash, PreviousEntryHash: r.PreviousEntryHash, AcceptedAt: r.AcceptedAt}
	if p.Digest(p.LedgerEntryMessage(entry)) != r.EntryHash {
		return ErrProtocol
	}
	msg := p.QualifiedMAUReceiptMessage(p.Version, n.state.Scope, b.BatchID, b.DeploymentID, r.LedgerIndex, r.EntryHash, r.PreviousEntryHash, r.BatchHash, r.Period, r.RulesetVersion, r.QualifiedMAUCount, r.CommitmentHash, r.Revision, r.SupersedesBatchID, r.AcceptedAt, r.CheckpointDate, r.RegistryKeyID)
	if !n.signed(msg, r.Signature) {
		return ErrProtocol
	}
	return nil
}
