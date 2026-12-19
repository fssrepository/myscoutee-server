package registry

import (
	"context"
	"github.com/fssrepository/myscoutee-base/server/go/common/security/crypto"
	p "github.com/fssrepository/myscoutee-registry/registry/protocol"
	"path/filepath"
	"regexp"
	"strconv"
)

var (
	reviewPattern      = regexp.MustCompile("^opr_[0-9a-f]{32}$")
	eligibilityPattern = regexp.MustCompile("^ope_[0-9a-f]{32}$")
)

type claimEvidence struct {
	Schema int                          `json:"schema_version"`
	Status p.OperatorClaimStatusReceipt `json:"status"`
}
type ClaimStatus struct {
	Claimed                                                                                               bool
	ClaimedAt, Name, Avatar, Group, Link, Capability, Reason, Status, SubmittedAt, LegalName, Eligibility string
}

func (n *Network) Scope() string { return n.state.Scope }
func (n *Network) verifyStatus(s *p.OperatorClaimStatusReceipt, claim *journalEntry, legacy bool) bool {
	if s.DeploymentID != n.DeploymentID() || s.RegistryScope != n.state.Scope || s.RegistryKeyID != n.keyID() || !actionPattern.MatchString(s.ClaimActionID) || s.ClaimAuditIndex <= 0 ||
		!crypto.ValidHash(s.ClaimAuditHash) || !groupPattern.MatchString(s.GroupID) || !canonical(s.LegalName) || len(s.LegalName) > 160 || !utc(s.SubmittedAt) ||
		!head(s.ReviewIndex, s.ReviewHash) || (s.ReviewID != "") != (s.ReviewIndex > 0) || s.ReviewID != "" && !reviewPattern.MatchString(s.ReviewID) || s.ApprovedAt != "" && (s.ReviewID == "" || !utc(s.ApprovedAt)) {
		return false
	}
	switch s.VerificationStatus {
	case "APPROVED":
		if s.ApprovedAt == "" {
			return false
		}
	case "REJECTED":
		if s.ReviewID == "" || s.ApprovedAt != "" {
			return false
		}
	case "PENDING_REVIEW":
		if s.ReviewID != "" {
			return false
		}
	case "WITHDRAWN":
	default:
		return false
	}
	if claim == nil {
		if legacy || s.VerificationStatus != "WITHDRAWN" || s.EligibilityStatus != "inactive" {
			return false
		}
	} else {
		r := &claim.Receipt
		if !claim.claimBoundary() || r.ActionID != s.ClaimActionID || r.AuditIndex != s.ClaimAuditIndex || r.AuditHash != s.ClaimAuditHash || r.GroupID != s.GroupID ||
			claim.structuredClaim() && claim.LegalName != s.LegalName || r.AcceptedAt != s.SubmittedAt {
			return false
		}
	}
	if legacy {
		if s.EligibilityStatus != "" || s.EligibilityID != "" || s.EligibilityIndex != 0 || s.EligibilityHash != "" {
			return false
		}
		msg, err := crypto.Canonical(true, "myscoutee-registry-operator-claim-status-receipt-v1", s.DeploymentID, s.ClaimActionID, strconv.FormatInt(s.ClaimAuditIndex, 10), s.ClaimAuditHash, s.GroupID, s.LegalName, s.VerificationStatus, s.SubmittedAt, s.ReviewID, strconv.FormatInt(s.ReviewIndex, 10), s.ReviewHash, s.ApprovedAt, s.RegistryScope, s.RegistryKeyID)
		return err == nil && n.signed(msg, s.Signature)
	}
	if !head(s.EligibilityIndex, s.EligibilityHash) || (s.EligibilityID != "") != (s.EligibilityIndex > 0) || s.EligibilityID != "" && !eligibilityPattern.MatchString(s.EligibilityID) ||
		s.EligibilityStatus == "suspended" && s.EligibilityIndex == 0 {
		return false
	}
	if s.VerificationStatus == "APPROVED" {
		if s.EligibilityStatus != "active" && s.EligibilityStatus != "suspended" {
			return false
		}
	} else if s.EligibilityStatus != "inactive" {
		return false
	}
	return n.signed(p.OperatorClaimStatusReceiptMessage(*s), s.Signature)
}

func statusRank(s string) int {
	switch s {
	case "PENDING_REVIEW":
		return 0
	case "WITHDRAWN":
		return 2
	}
	return 1
}
func newerClaim(a, b *p.OperatorClaimStatusReceipt) bool {
	if a == nil {
		return true
	}
	if a.ClaimActionID != b.ClaimActionID {
		return b.ClaimAuditIndex > a.ClaimAuditIndex
	}
	if a.ClaimAuditIndex != b.ClaimAuditIndex || a.ClaimAuditHash != b.ClaimAuditHash || statusRank(b.VerificationStatus) < statusRank(a.VerificationStatus) {
		return false
	}
	if a.ReviewID != "" && (a.ReviewID != b.ReviewID || a.ReviewIndex != b.ReviewIndex || a.ReviewHash != b.ReviewHash || a.ApprovedAt != b.ApprovedAt) {
		return false
	}
	if a.EligibilityStatus != "" && (b.EligibilityIndex < a.EligibilityIndex || b.EligibilityIndex == a.EligibilityIndex &&
		(b.EligibilityID != a.EligibilityID || b.EligibilityHash != a.EligibilityHash || a.VerificationStatus == "APPROVED" && b.VerificationStatus == "APPROVED" && a.EligibilityStatus != b.EligibilityStatus)) {
		return false
	}
	return a.VerificationStatus != "WITHDRAWN" || a.ReviewID == b.ReviewID
}
func (n *Network) previousStatus(file string, entries []journalEntry) (*p.OperatorClaimStatusReceipt, error) {
	var saved claimEvidence
	found, err := readStored(file, &saved)
	if !found || err != nil {
		return nil, err
	}
	if saved.Schema != 1 && saved.Schema != 2 {
		return nil, ErrState
	}
	for i := range entries {
		if entries[i].Receipt.ActionID == saved.Status.ClaimActionID && n.verifyStatus(&saved.Status, &entries[i], saved.Schema == 1) {
			return &saved.Status, nil
		}
	}
	return nil, ErrState
}

func (s *ClaimStatus) applyStatus(v *p.OperatorClaimStatusReceipt, withdrawn bool) {
	s.Status, s.SubmittedAt, s.LegalName, s.Name, s.Eligibility = v.VerificationStatus, v.SubmittedAt, v.LegalName, v.LegalName, v.EligibilityStatus
	if withdrawn || v.VerificationStatus == "WITHDRAWN" {
		s.Status, s.Eligibility = "WITHDRAWN", "inactive"
		s.Claimed, s.ClaimedAt, s.Group, s.Link = false, "", "", ""
	}
}

func (n *Network) ClaimStatus(ctx context.Context) (*ClaimStatus, error) {
	entries, err := n.journal()
	if err != nil {
		return nil, err
	}
	s := &ClaimStatus{Status: "NOT_SUBMITTED", Capability: "AVAILABLE"}
	var claim *journalEntry
	own, withdrawn := "", false
	for i := range entries {
		e := &entries[i]
		r := &e.Receipt
		switch e.Action {
		case p.OperatorActionClaim:
			s.Claimed, s.ClaimedAt, s.Avatar, s.Group, s.Link = true, r.AcceptedAt, e.OperatorAvatarURL, r.GroupID, ""
			own, claim, withdrawn, s.Name = r.GroupID, nil, false, e.OperatorName
			if e.structuredClaim() {
				claim, s.Name = e, e.LegalName
			}
		case p.OperatorActionWithdrawClaim, p.OperatorActionDeactivateDeployment:
			s.Claimed, s.ClaimedAt, s.Group, s.Link = false, "", "", ""
			if e.Action == p.OperatorActionWithdrawClaim {
				s.Group = r.GroupID
			}
			withdrawn = claim != nil
		case p.OperatorActionRedeemClientToken:
			s.Claimed, s.Group, s.Link = true, r.GroupID, r.LinkID
			if tokenClaim(*r) {
				s.ClaimedAt, claim, withdrawn, own = r.AcceptedAt, e, false, r.GroupID
			}
		case p.OperatorActionRevokeGroupLink:
			if r.SubjectDeploymentID == n.DeploymentID() {
				s.Group, s.Link = own, ""
			}
		}
	}
	if s.Claimed {
		s.Status = "VERIFIED"
	}
	file := filepath.Join(n.store.dir, "receipts", "operator-claim-status.json")
	var prior *p.OperatorClaimStatusReceipt
	if claim != nil {
		s.SubmittedAt, s.Status = claim.Receipt.AcceptedAt, "PENDING_REVIEW"
		if withdrawn {
			s.Status = "WITHDRAWN"
		}
		if claim.structuredClaim() {
			s.Name, s.LegalName = claim.LegalName, claim.LegalName
		}
		prior, err = n.previousStatus(file, entries)
		if err != nil {
			return nil, err
		}
		if prior != nil {
			s.applyStatus(prior, withdrawn)
		}
	}
	var result p.OperatorClaimStatusResponse
	if err = n.request(ctx, p.OperatorClaimStatusPathPrefix+n.DeploymentID(), nil, &result); err != nil {
		if h, ok := err.(*HTTPError); ok && h.Status == 404 {
			if h.Code == "not_found" {
				s.Capability, s.Reason = "BACKEND_UNAVAILABLE", "operator.claim.verification.backend.unavailable"
				return s, nil
			}
			if h.Code == "operator_claim_not_found" && claim == nil {
				return s, nil
			}
		}
		return nil, err
	}
	v := &result.Status
	if result.ProtocolVersion != p.Version || result.RegistryScope != n.state.Scope || !n.verifyStatus(v, claim, false) || !newerClaim(prior, v) || withdrawn && v.VerificationStatus != "WITHDRAWN" {
		return nil, ErrProtocol
	}
	if claim != nil {
		if prior == nil || *prior != *v {
			if err = writeStored(file, claimEvidence{2, *v}, true); err != nil {
				return nil, err
			}
		}
		s.applyStatus(v, false)
	}
	return s, nil
}

// Fetch both affected groups in a single traversal of a signed snapshot.
func (n *Network) ClaimedRows(ctx context.Context, current, previous string) (*p.LeaderboardRowDto, *p.LeaderboardRowDto, error) {
	if current == "" {
		return nil, nil, ErrProtocol
	}
	if previous == current {
		previous = ""
	}
	var a, b *p.LeaderboardRowDto
	q := LeaderboardQuery{View: "claimed", Limit: new(int32(100))}
	for i := 0; i < 1000; i++ {
		page, err := n.Leaderboard(ctx, q)
		if err != nil {
			return nil, nil, err
		}
		for _, r := range page.Rows {
			if r.GroupID == current {
				a = &r
			} else if previous != "" && r.GroupID == previous {
				b = &r
			}
		}
		if a != nil && (previous == "" || b != nil) || page.Next == "" {
			return a, b, nil
		}
		q.Cursor = page.Next
	}
	return nil, nil, ErrProtocol
}
