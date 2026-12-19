package registry

import (
	"context"
	"github.com/fssrepository/myscoutee-base/server/go/common/security/crypto"
	p "github.com/fssrepository/myscoutee-registry/registry/protocol"
	"net/url"
	"regexp"
	"strings"
)

var (
	actionPattern        = regexp.MustCompile("^opa_[0-9a-f]{32}$")
	linkPattern          = regexp.MustCompile("^opl_[0-9a-f]{32}$")
	operatorTokenPattern = regexp.MustCompile("^opt_[0-9a-f]{32}$")
	emailLocal           = regexp.MustCompile("^[a-z0-9!#$%&'*+/=?^_`{|}~.-]+$")
	domainLabel          = regexp.MustCompile("^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?$")
)

func validContact(mail string) bool {
	local, domain, ok := strings.Cut(mail, "@")
	if !ok || len(mail) > 254 || len(local) > 64 || !emailLocal.MatchString(local) || strings.HasPrefix(local, ".") || strings.HasSuffix(local, ".") || strings.Contains(local, "..") {
		return false
	}
	parts := strings.Split(domain, ".")
	for _, v := range parts {
		if !domainLabel.MatchString(v) {
			return false
		}
	}
	return len(parts) > 1
}
func secureURL(raw string) bool {
	u, err := url.Parse(raw)
	return err == nil && len(raw) <= 2048 && strings.HasPrefix(raw, "https://") && u.Hostname() != "" && u.User == nil && !strings.ContainsAny(raw, "# \t\r\n\\")
}
func claimField(value string, max int) bool {
	return len(value) <= max && strings.TrimSpace(value) == value && canonical(value)
}

func normalizeAction(q *p.OperatorActionRequest) error {
	for _, v := range []*string{&q.Action, &q.OperatorName, &q.OperatorAvatarURL, &q.ClientToken, &q.TokenID, &q.LinkID, &q.IdempotencyKey} {
		*v = strings.TrimSpace(*v)
	}
	if q.IdempotencyKey != "" && !tokenPattern.MatchString(q.IdempotencyKey) || q.OperatorName != "" || q.Action != p.OperatorActionClaim && q.OperatorAvatarURL != "" ||
		q.Action != p.OperatorActionRedeemClientToken && q.ClientToken != "" || q.Action != p.OperatorActionIssueClientToken && q.TokenTTLSeconds != 0 ||
		q.Action != p.OperatorActionRevokeClientToken && q.TokenID != "" || q.Action != p.OperatorActionRevokeGroupLink && q.LinkID != "" {
		return ErrInput
	}
	switch q.Action {
	case p.OperatorActionClaim:
		if !claimField(q.LegalName, 160) || !claimField(q.RegistrationNumber, 80) || !claimField(q.Jurisdiction, 80) || !claimField(q.RegisteredAddress, 500) ||
			!secureURL(q.Website) || !claimField(q.VerificationContactName, 120) || !claimField(q.VerificationContactRole, 120) || !validContact(q.VerificationContactEmail) ||
			!q.AuthorityAttested || q.OperatorAvatarURL != "" && !secureURL(q.OperatorAvatarURL) {
			return ErrInput
		}
	case p.OperatorActionIssueClientToken:
		if q.TokenTTLSeconds == 0 {
			q.TokenTTLSeconds = 300
		}
		if q.TokenTTLSeconds < 60 || q.TokenTTLSeconds > 3600 {
			return ErrInput
		}
	case p.OperatorActionRevokeClientToken:
		if !operatorTokenPattern.MatchString(q.TokenID) {
			return ErrInput
		}
	case p.OperatorActionRedeemClientToken:
		if !tokenPattern.MatchString(q.ClientToken) {
			return ErrInput
		}
	case p.OperatorActionRevokeGroupLink:
		if !linkPattern.MatchString(q.LinkID) {
			return ErrInput
		}
	case p.OperatorActionWithdrawClaim, p.OperatorActionDeactivateDeployment, p.OperatorActionReactivateDeployment:
	default:
		return ErrInput
	}
	return nil
}

type actionResponse struct {
	Version   string                  `json:"protocol_version"`
	Scope     string                  `json:"registry_scope"`
	Duplicate *bool                   `json:"duplicate"`
	Receipt   p.OperatorActionReceipt `json:"receipt"`
}

type ActionOutcome struct {
	Duplicate                   bool
	IdempotencyKey, ClientToken string
	Receipt                     p.OperatorActionReceipt
}

func tokenClaim(r p.OperatorActionReceipt) bool {
	return r.Action == p.OperatorActionRedeemClientToken && r.ClaimState == p.OperatorClaimStatePendingReview && r.LinkID == ""
}
func (n *Network) verifyAction(q *journalEntry, dup bool, r p.OperatorActionReceipt) bool {
	if r.AuditIndex <= 0 || !crypto.ValidHash(r.PreviousAuditHash) || !actionPattern.MatchString(r.ActionID) ||
		!deploymentPattern.MatchString(r.SubjectDeploymentID) || r.RelatedDeploymentID != "" && !deploymentPattern.MatchString(r.RelatedDeploymentID) ||
		!utc(r.AcceptedAt) || r.DeploymentID != n.DeploymentID() || q.Action != r.Action || r.RegistryScope != n.state.Scope || r.RegistryKeyID != n.keyID() ||
		r.GroupID != "" && !groupPattern.MatchString(r.GroupID) || r.LinkID != "" && !linkPattern.MatchString(r.LinkID) || r.TokenID != "" && !operatorTokenPattern.MatchString(r.TokenID) ||
		r.TokenExpiresAt != "" && !utc(r.TokenExpiresAt) || r.ClientTokenHash != "" && !crypto.ValidHash(r.ClientTokenHash) || strings.ContainsAny(r.ClaimState, "\r\n") {
		return false
	}
	if tokenClaim(r) {
		if !actionPattern.MatchString(r.SourceClaimActionID) || !crypto.ValidHash(r.SourcePrivateRecordHash) || r.GroupID == "" || r.RelatedDeploymentID == "" || r.SubjectDeploymentID != n.DeploymentID() || r.TokenID == "" {
			return false
		}
	} else if r.SourceClaimActionID != "" || r.SourcePrivateRecordHash != "" {
		return false
	}
	if q.structuredClaim() && (r.ClaimState != p.OperatorClaimStatePendingReview || r.GroupID == "") ||
		r.Action == p.OperatorActionDeactivateDeployment && (r.GroupID != "") != (r.ClaimState == p.OperatorClaimStateWithdrawn) {
		return false
	}
	audit := p.OperatorAuditMessage(r.AuditIndex, r.ActionID, r.DeploymentID, r.SubjectDeploymentID, r.RelatedDeploymentID, r.Action, q.PayloadHash, r.AcceptedAt, r.ClaimState, r.GroupID, r.LinkID, r.TokenID, r.ClientTokenHash, r.SourceClaimActionID, r.SourcePrivateRecordHash, r.TokenExpiresAt, r.PreviousAuditHash)
	if p.Digest(audit) != r.AuditHash || !n.signed(p.OperatorActionReceiptMessage(r), r.Signature) {
		return false
	}
	if r.Action == p.OperatorActionIssueClientToken {
		if r.TokenID == "" || r.ClientTokenHash == "" || r.TokenExpiresAt == "" {
			return false
		}
		if !dup {
			return tokenPattern.MatchString(r.ClientToken) && crypto.SHA256([]byte(r.ClientToken)) == r.ClientTokenHash
		}
	}
	return r.ClientToken == "" && (r.Action != p.OperatorActionRedeemClientToken || r.ClientTokenHash == q.ClientTokenHash)
}

func (n *Network) Apply(ctx context.Context, q p.OperatorActionRequest) (*ActionOutcome, error) {
	if err := normalizeAction(&q); err != nil {
		return nil, err
	}
	q.ProtocolVersion, q.RegistryScope, q.DeploymentID = p.Version, n.state.Scope, n.DeploymentID()
	entry := newJournalEntry(q)
	if q.ClientToken != "" {
		entry.ClientTokenHash = crypto.SHA256([]byte(q.ClientToken))
	}
	q.PayloadHash = entry.payload()
	if q.IdempotencyKey == "" {
		var err error
		q.IdempotencyKey, err = n.actionKey(q, entry.ClientTokenHash)
		if err != nil {
			return nil, err
		}
	}
	q.Timestamp, q.Nonce, q.Signature = n.signer.signedRequest(p.OperatorActionPath, q.RegistryScope, q.DeploymentID, q.IdempotencyKey, q.PayloadHash)
	entry.Timestamp, entry.Nonce, entry.Signature, entry.PayloadHash, entry.IdempotencyKey = q.Timestamp, q.Nonce, q.Signature, q.PayloadHash, q.IdempotencyKey
	var out actionResponse
	if err := n.request(ctx, p.OperatorActionPath, q, &out); err != nil {
		return nil, err
	}
	if out.Version != p.Version || out.Scope != n.state.Scope || out.Duplicate == nil || !n.verifyAction(&entry, *out.Duplicate, out.Receipt) {
		return nil, ErrProtocol
	}
	plaintext := out.Receipt.ClientToken
	out.Receipt.ClientToken = ""
	entry.Receipt = out.Receipt
	if err := n.saveEntry(entry); err != nil {
		return nil, err
	}
	return &ActionOutcome{*out.Duplicate, q.IdempotencyKey, plaintext, out.Receipt}, nil
}
