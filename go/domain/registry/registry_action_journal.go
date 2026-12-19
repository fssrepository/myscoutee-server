package registry

import (
	"cmp"
	"crypto/ed25519"
	"os"
	"path/filepath"
	"slices"
	"strconv"
	"strings"

	"github.com/fssrepository/myscoutee-base/server/go/common/security/crypto"
	p "github.com/fssrepository/myscoutee-registry/registry/protocol"
)

// No plaintext token is part of the durable request.
type journalEntry struct {
	Schema                   int                     `json:"schema_version"`
	ProtocolVersion          string                  `json:"protocol_version"`
	RegistryScope            string                  `json:"registry_scope"`
	DeploymentID             string                  `json:"deployment_id"`
	Timestamp                string                  `json:"request_timestamp"`
	Nonce                    string                  `json:"nonce"`
	IdempotencyKey           string                  `json:"idempotency_key"`
	Action                   string                  `json:"action"`
	OperatorName             string                  `json:"operator_name,omitempty"`
	OperatorAvatarURL        string                  `json:"operator_avatar_url,omitempty"`
	LegalName                string                  `json:"legal_name,omitempty"`
	RegistrationNumber       string                  `json:"registration_number,omitempty"`
	Jurisdiction             string                  `json:"jurisdiction,omitempty"`
	RegisteredAddress        string                  `json:"registered_address,omitempty"`
	Website                  string                  `json:"website,omitempty"`
	VerificationContactName  string                  `json:"verification_contact_name,omitempty"`
	VerificationContactRole  string                  `json:"verification_contact_role,omitempty"`
	VerificationContactEmail string                  `json:"verification_contact_email,omitempty"`
	AuthorityAttested        bool                    `json:"authority_attested,omitempty"`
	TokenTTLSeconds          int64                   `json:"token_ttl_seconds,omitempty"`
	TokenID                  string                  `json:"token_id,omitempty"`
	LinkID                   string                  `json:"link_id,omitempty"`
	PayloadHash              string                  `json:"payload_hash"`
	Signature                string                  `json:"request_signature"`
	ClientTokenHash          string                  `json:"client_token_hash,omitempty"`
	Receipt                  p.OperatorActionReceipt `json:"receipt"`
}

func newJournalEntry(q p.OperatorActionRequest) journalEntry {
	return journalEntry{Schema: 1, ProtocolVersion: q.ProtocolVersion, RegistryScope: q.RegistryScope, DeploymentID: q.DeploymentID, Timestamp: q.Timestamp, Nonce: q.Nonce, IdempotencyKey: q.IdempotencyKey, Action: q.Action, OperatorName: q.OperatorName, OperatorAvatarURL: q.OperatorAvatarURL, LegalName: q.LegalName, RegistrationNumber: q.RegistrationNumber, Jurisdiction: q.Jurisdiction, RegisteredAddress: q.RegisteredAddress, Website: q.Website, VerificationContactName: q.VerificationContactName, VerificationContactRole: q.VerificationContactRole, VerificationContactEmail: q.VerificationContactEmail, AuthorityAttested: q.AuthorityAttested, TokenTTLSeconds: q.TokenTTLSeconds, TokenID: q.TokenID, LinkID: q.LinkID, PayloadHash: q.PayloadHash, Signature: q.Signature}
}
func (e journalEntry) structuredClaim() bool {
	return e.Action == p.OperatorActionClaim && e.LegalName != ""
}
func (e journalEntry) claimBoundary() bool { return e.structuredClaim() || tokenClaim(e.Receipt) }
func (e journalEntry) payload() string {
	if e.structuredClaim() {
		return p.Digest(p.OperatorClaimPayload(e.LegalName, e.RegistrationNumber, e.Jurisdiction, e.RegisteredAddress, e.Website, e.VerificationContactName, e.VerificationContactRole, e.VerificationContactEmail, e.AuthorityAttested, e.OperatorAvatarURL))
	}
	return p.Digest(p.OperatorActionPayload(e.Action, e.OperatorName, e.OperatorAvatarURL, e.ClientTokenHash, e.TokenTTLSeconds, e.TokenID, e.LinkID))
}
func (n *Network) verifyEntry(e *journalEntry) bool {
	if e.Schema != 1 || e.ProtocolVersion != p.Version || e.RegistryScope != n.state.Scope || e.DeploymentID != n.DeploymentID() ||
		!utc(e.Timestamp) || !tokenPattern.MatchString(e.Nonce) || !tokenPattern.MatchString(e.IdempotencyKey) || e.ClientTokenHash != "" && !crypto.ValidHash(e.ClientTokenHash) ||
		e.payload() != e.PayloadHash {
		return false
	}
	signed := p.CanonicalRequest("POST", p.OperatorActionPath, p.Version, e.RegistryScope, e.DeploymentID, e.Timestamp, e.Nonce, e.IdempotencyKey, e.PayloadHash)
	ok, err := crypto.VerifyBase64(n.signer.key.Public().(ed25519.PublicKey), signed, e.Signature)
	return err == nil && ok && n.verifyAction(e, true, e.Receipt)
}
func (n *Network) saveEntry(e journalEntry) error {
	path := filepath.Join(n.store.dir, "receipts", "operator-action-"+e.Receipt.ActionID+".json")
	var old journalEntry
	exists, err := readStored(path, &old)
	if err != nil {
		return ErrState
	}
	if exists {
		e.Nonce, e.Timestamp, e.Signature = old.Nonce, old.Timestamp, old.Signature
		if old != e || !n.verifyEntry(&old) {
			return ErrState
		}
		return nil
	}
	return writeStored(path, &e, false)
}
func (n *Network) journal() ([]journalEntry, error) {
	dir := filepath.Join(n.store.dir, "receipts")
	files, err := os.ReadDir(dir)
	if err != nil {
		return nil, ErrState
	}
	var entries []journalEntry
	for _, f := range files {
		name := f.Name()
		if !strings.HasPrefix(name, "operator-action-") || !strings.HasSuffix(name, ".json") {
			continue
		}
		var e journalEntry
		if ok, err := readStored(filepath.Join(dir, name), &e); err != nil || !ok || !n.verifyEntry(&e) || name != "operator-action-"+e.Receipt.ActionID+".json" {
			return nil, ErrState
		}
		entries = append(entries, e)
	}
	slices.SortFunc(entries, func(a, b journalEntry) int { return cmp.Compare(a.Receipt.AuditIndex, b.Receipt.AuditIndex) })
	return entries, nil
}
func idempotency(prefix string, parts ...string) string {
	data, _ := crypto.Canonical(false, parts...)
	return prefix + crypto.SHA256(data)[7:]
}
func (n *Network) actionKey(q p.OperatorActionRequest, tokenHash string) (string, error) {
	if q.Action == p.OperatorActionIssueClientToken {
		return randomToken("operator_"), nil
	}
	entries, err := n.journal()
	if err != nil {
		return "", err
	}
	scope, id, hash := q.RegistryScope, q.DeploymentID, q.PayloadHash
	reference, boundary, prefix := p.ZeroHash, n.state.RegistrationKey, ""
	switch q.Action {
	case p.OperatorActionClaim:
		for i := len(entries) - 1; i >= 0; i-- {
			e := &entries[i]
			if e.claimBoundary() || e.Action == p.OperatorActionWithdrawClaim {
				if e.structuredClaim() && e.PayloadHash == hash {
					return e.IdempotencyKey, nil
				}
				boundary = e.Receipt.AuditHash
				break
			}
		}
		return idempotency("claim_", "myscoutee-registry-operator-claim-idempotency-v1", scope, id, hash, boundary), nil
	case p.OperatorActionDeactivateDeployment, p.OperatorActionReactivateDeployment:
		for i := len(entries) - 1; i >= 0; i-- {
			e := &entries[i]
			if e.Action == p.OperatorActionDeactivateDeployment || e.Action == p.OperatorActionReactivateDeployment {
				if e.Action == q.Action && e.PayloadHash == hash {
					return e.IdempotencyKey, nil
				}
				boundary = e.Receipt.AuditHash
				break
			}
		}
		prefix = "deactivate_"
		if q.Action == p.OperatorActionReactivateDeployment {
			prefix = "reactivate_"
		}
		return idempotency(prefix, "myscoutee-registry-operator-lifecycle-idempotency-v1", scope, id, q.Action, boundary, hash), nil
	case p.OperatorActionWithdrawClaim:
		prefix = "withdraw_"
		for i := len(entries) - 1; i >= 0; i-- {
			e := &entries[i]
			if e.claimBoundary() {
				data, _ := crypto.Canonical(false, e.Receipt.ActionID, strconv.FormatInt(e.Receipt.AuditIndex, 10), e.Receipt.AuditHash)
				reference = crypto.SHA256(data)
				break
			}
			if e.Action == q.Action && e.PayloadHash == hash {
				return e.IdempotencyKey, nil
			}
		}
	case p.OperatorActionRedeemClientToken:
		reference, prefix = tokenHash, "redeem_"
	case p.OperatorActionRevokeClientToken:
		reference, prefix = q.TokenID, "revoke_token_"
	case p.OperatorActionRevokeGroupLink:
		reference, prefix = q.LinkID, "revoke_link_"
	default:
		return "", ErrInput
	}
	if q.Action != p.OperatorActionWithdrawClaim {
		for i := range entries {
			e := &entries[i]
			if e.Action == q.Action && e.PayloadHash == hash {
				return e.IdempotencyKey, nil
			}
		}
	}
	return idempotency(prefix, "myscoutee-registry-operator-reference-idempotency-v1", scope, id, q.Action, reference, hash), nil
}
