package registry

import (
	"context"
	"github.com/fssrepository/myscoutee-base/server/go/common/security/crypto"
	p "github.com/fssrepository/myscoutee-registry/registry/protocol"
)

func IdentityToken(prefix string) string { return randomToken(prefix) }
func ValidIdentityToken(s string) bool   { return tokenPattern.MatchString(s) }

func (n *Network) VerifyIdentityEvent(e p.GlobalIdentityEvent, action string) error {
	if e.EventIndex <= 0 || e.Action != action || e.DeploymentID != n.DeploymentID() || e.RegistryScope != n.Scope() || e.RegistryKeyID != n.keyID() || e.DeduplicatedCount < 0 || e.ReportedCount < e.DeduplicatedCount ||
		!crypto.ValidHash(e.AggregateCommitment) || !tokenPattern.MatchString(e.EventID) || !periodPattern.MatchString(e.Period) || !crypto.ValidHash(e.PreviousEventHash) || !utc(e.AcceptedAt) ||
		p.Digest(p.GlobalIdentityEventHashMessage(e)) != e.EventHash || !n.signed(p.GlobalIdentityEventReceiptMessage(e), e.Signature) {
		return ErrProtocol
	}
	return nil
}
func (n *Network) VerifyIdentityReceipt(r p.GlobalIdentityMutationResponse, action string) error {
	if r.ProtocolVersion != p.Version || r.RegistryScope != n.Scope() || r.RegistryPublicKey != n.state.Registration.Receipt.RegistryPublicKey || !tokenPattern.MatchString(r.Link.LinkID) || r.Link.DeploymentID != n.DeploymentID() || r.Link.LatestEventIndex != r.Event.EventIndex || r.Link.LatestEventHash != r.Event.EventHash {
		return ErrProtocol
	}
	return n.VerifyIdentityEvent(r.Event, action)
}

// The idempotency key and payload stay fixed on retry. Only the request envelope changes.
func (n *Network) MutateIdentity(ctx context.Context, action string, link p.GlobalIdentityLinkRequest, change p.GlobalIdentityLinkActionRequest) (p.GlobalIdentityMutationResponse, error) {
	var response struct {
		p.GlobalIdentityMutationResponse
		Duplicate *bool `json:"duplicate"`
	}
	var err error
	if action == p.GlobalIdentityActionLink {
		link.Timestamp, link.Nonce, link.Signature = n.signer.signedRequest(p.GlobalIdentityLinkPath, n.Scope(), n.DeploymentID(), link.IdempotencyKey, link.PayloadHash)
		err = n.request(ctx, p.GlobalIdentityLinkPath, link, &response)
	} else {
		change.Timestamp, change.Nonce, change.Signature = n.signer.signedRequest(p.GlobalIdentityLinkActionPath, n.Scope(), n.DeploymentID(), change.IdempotencyKey, change.PayloadHash)
		err = n.request(ctx, p.GlobalIdentityLinkActionPath, change, &response)
	}
	if err != nil {
		return p.GlobalIdentityMutationResponse{}, err
	}
	if response.Duplicate == nil {
		return p.GlobalIdentityMutationResponse{}, ErrProtocol
	}
	r := response.GlobalIdentityMutationResponse
	r.Duplicate = *response.Duplicate
	return r, n.VerifyIdentityReceipt(r, action)
}
