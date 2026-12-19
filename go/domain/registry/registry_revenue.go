package registry

import (
	"context"
	"regexp"
	"time"

	"github.com/fssrepository/myscoutee-base/server/go/common/security/crypto"
	p "github.com/fssrepository/myscoutee-registry/registry/protocol"
)

var RevenueBatchID = regexp.MustCompile("^revbatch_[0-9a-f]{32}$")

func (n *Network) SignRevenue(q *p.RevenueBatchRequest) {
	q.Timestamp, q.Nonce, q.Signature = n.signer.signedRequest(p.RevenueBatchPath, n.Scope(), n.DeploymentID(), q.IdempotencyKey, q.PayloadHash)
}

func (n *Network) SubmitRevenue(ctx context.Context, q p.RevenueBatchRequest) (p.RevenueBatchResponse, error) {
	var response struct {
		p.RevenueBatchResponse
		Duplicate *bool `json:"duplicate"`
		Receipt   struct {
			p.RevenueReceipt
			Count *int64 `json:"currency_count"`
		} `json:"receipt"`
	}
	if err := n.request(ctx, p.RevenueBatchPath, q, &response); err != nil {
		return p.RevenueBatchResponse{}, err
	}
	if response.Duplicate == nil || response.Receipt.Count == nil {
		return p.RevenueBatchResponse{}, ErrProtocol
	}
	b := response.RevenueBatchResponse
	b.Duplicate = *response.Duplicate
	b.Receipt = response.Receipt.RevenueReceipt
	b.Receipt.CurrencyCount = *response.Receipt.Count
	r := b.Receipt
	at, err := crypto.UTCTimestamp(r.AcceptedAt)
	if err != nil || at.UTC().Format(time.DateOnly) != r.CheckpointDate || !RevenueBatchID.MatchString(b.BatchID) || b.ProtocolVersion != p.Version ||
		b.RegistryScope != n.Scope() || b.DeploymentID != n.DeploymentID() || b.IdempotencyKey != q.IdempotencyKey ||
		r.RegistryScope != n.Scope() || r.LedgerIndex <= 0 || r.Kind != q.Kind || r.Period != q.Period || r.Revision != q.Revision || r.SupersedesBatchID != q.SupersedesBatchID || r.RulesetVersion != q.RulesetVersion ||
		r.CommissionRateBasisPoints != q.CommissionRateBasisPoints || r.CurrencyCount != int64(len(q.Currencies)) || r.RegistryKeyID != n.keyID() || r.RegistryPublicKey != n.state.Registration.Receipt.RegistryPublicKey ||
		!crypto.ValidHash(r.EntryHash) || !crypto.ValidHash(r.PreviousEntryHash) || r.BatchHash != q.PayloadHash {
		return b, ErrProtocol
	}
	msg := p.RevenueReceiptMessage(p.Version, n.Scope(), b.BatchID, b.DeploymentID, r.LedgerIndex, r.EntryHash, r.PreviousEntryHash, r.BatchHash, r.Kind, r.Period, r.Revision, r.SupersedesBatchID, r.RulesetVersion, r.CommissionRateBasisPoints, r.CurrencyCount, r.AcceptedAt, r.CheckpointDate, r.RegistryKeyID)
	if !n.signed(msg, r.Signature) {
		return b, ErrProtocol
	}
	return b, nil
}
