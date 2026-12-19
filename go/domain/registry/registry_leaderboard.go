package registry

import (
	"bytes"
	"context"
	"crypto/ed25519"
	"encoding/json"
	"github.com/fssrepository/myscoutee-base/server/go/common/security/crypto"
	p "github.com/fssrepository/myscoutee-registry/registry/protocol"
	"net/url"
	"regexp"
	"strconv"
	"strings"
)

var snapshotPattern = regexp.MustCompile("^snap_[0-9a-f]{32}$")

type leaderboardCursor struct {
	Version                   int    `json:"version"`
	Kind                      string `json:"kind"`
	View                      string `json:"view"`
	GroupID                   string `json:"group_id"`
	FromPeriod                string `json:"from_period"`
	AfterWeight               *int64 `json:"after_weight"`
	AfterID                   string `json:"after_id"`
	SnapshotID                string `json:"snapshot_id"`
	ThroughPeriod             string `json:"through_period"`
	ThroughLedgerIndex        *int64 `json:"through_ledger_index"`
	ThroughAuditIndex         *int64 `json:"through_audit_index"`
	ThroughReviewIndex        *int64 `json:"through_review_index"`
	ThroughEligibilityIndex   *int64 `json:"through_eligibility_index"`
	ThroughTransferEventIndex *int64 `json:"through_transfer_event_index"`
	LedgerHeadHash            string `json:"ledger_head_hash"`
	AuditHeadHash             string `json:"audit_head_hash"`
	ReviewHeadHash            string `json:"review_head_hash"`
	EligibilityHeadHash       string `json:"eligibility_head_hash"`
	TransferEventHeadHash     string `json:"transfer_event_head_hash"`
	CreatedAt                 string `json:"created_at"`
}

func head(index int64, hash string) bool {
	return index >= 0 && crypto.ValidHash(hash) && (index == 0) == (hash == p.ZeroHash)
}
func (c *leaderboardCursor) matches(s p.LeaderboardSnapshotDto) bool {
	return c == nil || (c.SnapshotID == s.SnapshotID &&
		c.ThroughPeriod == s.ThroughPeriod &&
		*c.ThroughLedgerIndex == s.ThroughLedgerIndex &&
		*c.ThroughAuditIndex == s.ThroughAuditIndex &&
		*c.ThroughReviewIndex == s.ThroughReviewIndex &&
		*c.ThroughEligibilityIndex == s.ThroughEligibilityIndex &&
		*c.ThroughTransferEventIndex == s.ThroughTransferEventIndex &&
		c.LedgerHeadHash == s.LedgerHeadHash &&
		c.AuditHeadHash == s.AuditHeadHash &&
		c.ReviewHeadHash == s.ReviewHeadHash &&
		c.EligibilityHeadHash == s.EligibilityHeadHash &&
		c.TransferEventHeadHash == s.TransferEventHeadHash &&
		c.CreatedAt == s.CreatedAt)
}
func (n *Network) verifyCursor(value, view, group string) (*leaderboardCursor, error) {
	if value == "" {
		return nil, nil
	}
	raw, sig, err := decodeCursor(value)
	if err != nil {
		return nil, err
	}
	var c leaderboardCursor
	decoder := json.NewDecoder(bytes.NewReader(raw))
	decoder.DisallowUnknownFields()
	if !json.Valid(raw) || decoder.Decode(&c) != nil || c.Version != 2 && c.Version != 3 {
		return nil, ErrInput
	}
	prefix := "myscoutee-registry-leaderboard-cursor-v" + strconv.Itoa(c.Version) + "\n"
	if !ed25519.Verify(n.key, append([]byte(prefix), raw...), sig) {
		return nil, ErrInput
	}
	if c.Version == 2 {
		if c.ThroughTransferEventIndex != nil || c.TransferEventHeadHash != "" {
			return nil, ErrInput
		}
		c.ThroughTransferEventIndex = new(int64)
		c.TransferEventHeadHash = p.ZeroHash
	}
	kind := "rows"
	if group != "" {
		kind = "deployments"
	}
	if c.Kind != kind || c.View != view || c.GroupID != group || c.AfterWeight == nil || *c.AfterWeight < 0 || strings.TrimSpace(c.AfterID) == "" ||
		!snapshotPattern.MatchString(c.SnapshotID) || !periodPattern.MatchString(c.FromPeriod) || !periodPattern.MatchString(c.ThroughPeriod) ||
		c.ThroughLedgerIndex == nil || c.ThroughAuditIndex == nil || c.ThroughReviewIndex == nil || c.ThroughEligibilityIndex == nil || c.ThroughTransferEventIndex == nil ||
		*c.ThroughLedgerIndex < 0 || *c.ThroughAuditIndex < 0 || !crypto.ValidHash(c.LedgerHeadHash) || !crypto.ValidHash(c.AuditHeadHash) ||
		!head(*c.ThroughReviewIndex, c.ReviewHeadHash) || !head(*c.ThroughEligibilityIndex, c.EligibilityHeadHash) || !head(*c.ThroughTransferEventIndex, c.TransferEventHeadHash) || !utc(c.CreatedAt) {
		return nil, ErrInput
	}
	return &c, nil
}

// The signed boundary includes zero indices. A missing field must not become a zero.
type snapshot struct{ p.LeaderboardSnapshotDto }

func (s *snapshot) UnmarshalJSON(data []byte) error {
	var v struct {
		p.LeaderboardSnapshotDto
		ThroughLedgerIndex        *int64 `json:"through_ledger_index"`
		ThroughAuditIndex         *int64 `json:"through_audit_index"`
		ThroughReviewIndex        *int64 `json:"through_review_index"`
		ThroughEligibilityIndex   *int64 `json:"through_eligibility_index"`
		ThroughTransferEventIndex *int64 `json:"through_transfer_event_index"`
	}
	if json.Unmarshal(data, &v) != nil || v.ThroughLedgerIndex == nil || v.ThroughAuditIndex == nil || v.ThroughReviewIndex == nil || v.ThroughEligibilityIndex == nil || v.ThroughTransferEventIndex == nil {
		return ErrProtocol
	}
	s.LeaderboardSnapshotDto = v.LeaderboardSnapshotDto
	s.ThroughLedgerIndex = *v.ThroughLedgerIndex
	s.ThroughAuditIndex = *v.ThroughAuditIndex
	s.ThroughReviewIndex = *v.ThroughReviewIndex
	s.ThroughEligibilityIndex = *v.ThroughEligibilityIndex
	s.ThroughTransferEventIndex = *v.ThroughTransferEventIndex
	return nil
}
func (n *Network) verifySnapshot(s p.LeaderboardSnapshotDto) bool {
	return snapshotPattern.MatchString(s.SnapshotID) && s.FormulaVersion == p.LeaderboardFormulaVersion && s.RulesetVersion == p.LeaderboardRulesetVersion && periodPattern.MatchString(s.ThroughPeriod) &&
		s.ThroughLedgerIndex >= 0 && s.ThroughAuditIndex >= 0 && crypto.ValidHash(s.LedgerHeadHash) && crypto.ValidHash(s.AuditHeadHash) &&
		head(s.ThroughReviewIndex, s.ReviewHeadHash) && head(s.ThroughEligibilityIndex, s.EligibilityHeadHash) && head(s.ThroughTransferEventIndex, s.TransferEventHeadHash) &&
		rational(s.FounderUnitsNumerator, s.FounderUnitsDenominator) && rational(s.FounderShareNumerator, s.FounderShareDenominator) &&
		rational(s.MeasuredWeightNumerator, s.MeasuredWeightDenominator) && rational(s.ClaimedWeightNumerator, s.ClaimedWeightDenominator) &&
		utc(s.CreatedAt) && s.RegistryScope == n.state.Scope && s.RegistryKeyID == n.keyID() && s.SnapshotHash == p.Digest(p.LeaderboardSnapshotHashMessage(s)) && n.signed(p.LeaderboardSnapshotMessage(s), s.Signature)
}

type LeaderboardQuery struct {
	View, ThroughPeriod, Cursor, Group string
	Limit                              *int32
}
type LeaderboardPage struct {
	Snapshot          p.LeaderboardSnapshotDto
	Rows              []p.LeaderboardRowDto
	Deployments       []p.LeaderboardDeploymentDto
	View, Group, Next string
}

func validEligibility(view, claim, status string) bool {
	switch view {
	case "founder":
		return status == "active"
	case "unclaimed":
		return status == "inactive"
	case "claimed":
		return status == "active" || status == "suspended" || status == "inactive" || status == "partially-suspended"
	}
	switch claim {
	case "claimed":
		return status == "active"
	case "approved":
		return status == "active" || status == "suspended"
	default:
		return status == "inactive"
	}
}

func (n *Network) Leaderboard(ctx context.Context, q LeaderboardQuery) (*LeaderboardPage, error) {
	view, group := strings.TrimSpace(q.View), strings.TrimSpace(q.Group)
	path, params := p.LeaderboardPath, url.Values{}
	if view == "" {
		view = "claimed"
	}
	if group != "" {
		if !groupPattern.MatchString(group) {
			return nil, ErrInput
		}
		view = "claimed"
		path += "/groups/" + group + "/deployments"
	} else {
		if view != "claimed" && view != "unclaimed" && view != "founder" {
			return nil, ErrInput
		}
		params.Set("view", view)
	}
	if period := strings.TrimSpace(q.ThroughPeriod); period != "" {
		if !periodPattern.MatchString(period) {
			return nil, ErrInput
		}
		params.Set("through_period", period)
	}
	if queryLimit(q.Limit, 100, params) != nil {
		return nil, ErrInput
	}
	cur, err := n.verifyCursor(strings.TrimSpace(q.Cursor), view, group)
	if err != nil {
		return nil, err
	}
	if cur != nil {
		params.Set("cursor", strings.TrimSpace(q.Cursor))
	}
	if len(params) > 0 {
		path += "?" + params.Encode()
	}
	page := &LeaderboardPage{View: view, Group: group}
	if group != "" {
		var resp struct {
			p.LeaderboardDeploymentPageDto
			Snapshot snapshot `json:"snapshot"`
		}
		if err = n.request(ctx, path, nil, &resp); err != nil {
			return nil, err
		}
		if resp.GroupID != group || resp.Items == nil {
			return nil, ErrProtocol
		}
		for _, d := range resp.Items {
			if !deploymentPattern.MatchString(d.DeploymentID) || d.GroupID != group || !canonical(d.ClaimState) || !canonical(d.MembershipState) ||
				!validEligibility("", d.ClaimState, d.EligibilityStatus) || !rational(d.WeightNumerator, d.WeightDenominator) || !rational(d.ShareNumerator, d.ShareDenominator) {
				return nil, ErrProtocol
			}
		}
		page.Snapshot, page.Next, page.Deployments = resp.Snapshot.LeaderboardSnapshotDto, resp.NextCursor, resp.Items
	} else {
		var resp struct {
			View     string   `json:"view"`
			Next     string   `json:"next_cursor"`
			Snapshot snapshot `json:"snapshot"`
			Items    []struct {
				p.LeaderboardRowDto
				Count *int64 `json:"deployment_count"`
			} `json:"items"`
		}
		if err = n.request(ctx, path, nil, &resp); err != nil {
			return nil, err
		}
		if resp.View != view || resp.Items == nil {
			return nil, ErrProtocol
		}
		page.Rows = make([]p.LeaderboardRowDto, len(resp.Items))
		for i, r := range resp.Items {
			if r.View != view || !canonical(r.RowID) || !canonical(r.Label) || strings.ContainsAny(r.AvatarURL, "\r\n") || !canonical(r.ClaimState) || !validEligibility(view, r.ClaimState, r.EligibilityStatus) ||
				r.Count == nil || *r.Count < 0 || r.GroupID != "" && !groupPattern.MatchString(r.GroupID) || !rational(r.WeightNumerator, r.WeightDenominator) || !rational(r.ShareNumerator, r.ShareDenominator) {
				return nil, ErrProtocol
			}
			page.Rows[i] = r.LeaderboardRowDto
			page.Rows[i].DeploymentCount = *r.Count
		}
		page.Snapshot, page.Next = resp.Snapshot.LeaderboardSnapshotDto, resp.Next
	}
	next, err := n.verifyCursor(page.Next, view, group)
	if err != nil || !n.verifySnapshot(page.Snapshot) || !cur.matches(page.Snapshot) || !next.matches(page.Snapshot) {
		return nil, ErrProtocol
	}
	return page, nil
}
