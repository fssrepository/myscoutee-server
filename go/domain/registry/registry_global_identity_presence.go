package registry

import (
	"context"
	p "github.com/fssrepository/myscoutee-registry/registry/protocol"
	"slices"
)

func (n *Network) SignPresence(q *p.GlobalIdentityPresenceBatchRequest) {
	q.Timestamp, q.Nonce, q.Signature = n.signer.signedRequest(p.GlobalIdentityPresenceBatchPath, n.Scope(), n.DeploymentID(), q.IdempotencyKey, q.PayloadHash)
}
func (n *Network) SubmitPresence(ctx context.Context, q p.GlobalIdentityPresenceBatchRequest) (p.GlobalIdentityPresenceBatchResponse, error) {
	var response struct {
		p.GlobalIdentityPresenceBatchResponse
		Complete  *bool `json:"complete"`
		Duplicate *bool `json:"duplicate"`
	}
	if err := n.request(ctx, p.GlobalIdentityPresenceBatchPath, q, &response); err != nil {
		return p.GlobalIdentityPresenceBatchResponse{}, err
	}
	if response.Complete == nil || response.Duplicate == nil {
		return p.GlobalIdentityPresenceBatchResponse{}, ErrProtocol
	}
	r := response.GlobalIdentityPresenceBatchResponse
	r.Complete = *response.Complete
	r.Duplicate = *response.Duplicate
	return r, nil
}

// A retry can return a receipt signed for a previous attempt of the same chunk.
func (n *Network) VerifyPresence(q p.GlobalIdentityPresenceBatchRequest, hashes []string, r p.GlobalIdentityPresenceBatchResponse) error {
	if r.ProtocolVersion != p.Version || r.RegistryScope != n.Scope() || r.DeploymentID != n.DeploymentID() || r.SubmissionID != q.SubmissionID || r.Period != q.Period || r.Revision != q.Revision || r.ChunkIndex != q.ChunkIndex || r.ChunkCount != q.ChunkCount ||
		r.ReceivedChunkCount <= r.ChunkIndex || r.ReceivedChunkCount > q.ChunkCount || r.TotalCommitmentCount != q.TotalCommitmentCount || r.CommitmentSetHash != q.CommitmentSetHash ||
		!slices.Contains(hashes, r.RequestHash) || r.PayloadHash != q.PayloadHash || r.RegistryKeyID != n.keyID() || r.RegistryPublicKey != n.state.Registration.Receipt.RegistryPublicKey ||
		r.Complete != (r.ReceivedChunkCount == r.ChunkCount) || !utc(r.AcceptedAt) {
		return ErrProtocol
	}
	msg := p.GlobalIdentityPresenceChunkReceiptMessage(r)
	if r.ReceiptHash != p.Digest(msg) || !n.signed(msg, r.ReceiptSignature) {
		return ErrProtocol
	}
	if !r.Complete {
		if r.BatchID != "" || r.LinkedCount != 0 || r.UnlinkedCount != 0 || r.Event != nil || r.Snapshot != nil {
			return ErrProtocol
		}
		return nil
	}
	e, s := r.Event, r.Snapshot
	if e == nil || s == nil || r.LinkedCount != q.TotalCommitmentCount || r.UnlinkedCount != q.ReportedQMAUCount-q.TotalCommitmentCount || !batchPattern.MatchString(r.BatchID) || e.Period != q.Period {
		return ErrProtocol
	}
	if err := n.VerifyIdentityEvent(*e, p.GlobalIdentityActionPresence); err != nil {
		return err
	}
	if s.ProtocolVersion != p.Version || s.RegistryScope != n.Scope() || s.Period != e.Period || s.Revision <= 0 || s.LinkedObservationCount < 0 || s.GloballyUniqueLinkedCount < 0 || s.UnlinkedQMAUCount < 0 || s.CoveredDeploymentCount <= 0 ||
		s.ReportedQMAUCount != e.ReportedCount || s.DeduplicatedNetworkQMAU != e.DeduplicatedCount ||
		s.ReportedQMAUCount-s.UnlinkedQMAUCount != s.LinkedObservationCount || s.DeduplicatedNetworkQMAU-s.UnlinkedQMAUCount != s.GloballyUniqueLinkedCount || s.DuplicateReduction != e.ReportedCount-e.DeduplicatedCount ||
		s.ThroughEventIndex != e.EventIndex || s.ThroughEventHash != e.EventHash || s.GeneratedAt != e.AcceptedAt || s.AggregateCommitment != e.AggregateCommitment {
		return ErrProtocol
	}
	return nil
}
