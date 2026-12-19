package service

import (
	"context"
	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/mapper"
	p "github.com/fssrepository/myscoutee-registry/registry/protocol"
	"github.com/fssrepository/myscoutee-server/go/domain/registry"
	"go.mongodb.org/mongo-driver/v2/bson"
)

func networkStatus(err error) int {
	switch err {
	case nil:
		return 200
	case registry.ErrInput:
		return 400
	case registry.ErrNode, registry.ErrTrust, registry.ErrMissingState, registry.ErrState:
		return 500
	}
	if httpError, ok := err.(*registry.HTTPError); ok {
		switch httpError.Status {
		case 400, 404, 409, 410, 429, 503:
			return httpError.Status
		}
	}
	return 502
}
func (s OperatorRegistry) networkFor(row bson.M, disconnect bool) (*registry.Network, int) {
	selected := nested(row, "selection")
	deployment := mapper.Text(nested(row, "enrollment"), "deploymentCode")
	if !disconnect && (row["enabled"] != true || row["lifecycle"] != "REGISTERED") || selected == nil || deployment == "" || !s.Config.OutboundAllowed {
		return nil, 409
	}
	base, scope, code := s.target(mapper.Text(selected, "baseUrl"), mapper.Text(selected, "registryScope"))
	if code != 200 || scope == "" {
		return nil, 409
	}
	c := s.runtime(base, scope, mapper.Text(selected, "registryPublicKeyFingerprint"), false)
	n, err := registry.OpenNetwork(c, deployment)
	if err != nil {
		return nil, 500
	}
	return n, 200
}
func (s OperatorRegistry) network(ctx context.Context) (*registry.Network, int) {
	row, code := s.load(ctx)
	if code != 200 {
		return nil, code
	}
	return s.networkFor(row, false)
}
func leaderboardRow(r p.LeaderboardRowDto) bson.M {
	return bson.M{"rowId": r.RowID,
		"view":              r.View,
		"groupId":           mapper.Nullable(r.GroupID),
		"label":             r.Label,
		"avatarUrl":         mapper.Nullable(r.AvatarURL),
		"claimState":        r.ClaimState,
		"eligibilityStatus": r.EligibilityStatus,
		"deploymentCount":   r.DeploymentCount,
		"weightNumerator":   r.WeightNumerator,
		"weightDenominator": r.WeightDenominator,
		"shareNumerator":    r.ShareNumerator,
		"shareDenominator":  r.ShareDenominator}
}
func (s OperatorRegistry) Leaderboard(ctx context.Context, q registry.LeaderboardQuery) (bson.M, int) {
	n, code := s.network(ctx)
	if code != 200 {
		return nil, code
	}
	defer n.Close()
	page, err := n.Leaderboard(ctx, q)
	if err != nil {
		return nil, networkStatus(err)
	}
	v := page.Snapshot
	out := bson.M{"nextCursor": mapper.Nullable(page.Next), "snapshot": bson.M{"snapshotId": v.SnapshotID,
		"formulaVersion":            v.FormulaVersion,
		"rulesetVersion":            v.RulesetVersion,
		"throughPeriod":             v.ThroughPeriod,
		"throughLedgerIndex":        v.ThroughLedgerIndex,
		"throughAuditIndex":         v.ThroughAuditIndex,
		"throughReviewIndex":        v.ThroughReviewIndex,
		"throughEligibilityIndex":   v.ThroughEligibilityIndex,
		"throughTransferEventIndex": v.ThroughTransferEventIndex,
		"ledgerHeadHash":            v.LedgerHeadHash,
		"auditHeadHash":             v.AuditHeadHash,
		"reviewHeadHash":            v.ReviewHeadHash,
		"eligibilityHeadHash":       v.EligibilityHeadHash,
		"transferEventHeadHash":     v.TransferEventHeadHash,
		"founderUnitsNumerator":     v.FounderUnitsNumerator,
		"founderUnitsDenominator":   v.FounderUnitsDenominator,
		"founderShareNumerator":     v.FounderShareNumerator,
		"founderShareDenominator":   v.FounderShareDenominator,
		"measuredWeightNumerator":   v.MeasuredWeightNumerator,
		"measuredWeightDenominator": v.MeasuredWeightDenominator,
		"claimedWeightNumerator":    v.ClaimedWeightNumerator,
		"claimedWeightDenominator":  v.ClaimedWeightDenominator,
		"createdAt":                 v.CreatedAt,
		"snapshotHash":              v.SnapshotHash}}
	items := make([]bson.M, 0, len(page.Rows)+len(page.Deployments))
	if page.Group == "" {
		out["view"] = page.View
		for _, r := range page.Rows {
			items = append(items, leaderboardRow(r))
		}
	} else {
		out["groupId"] = page.Group
		for _, d := range page.Deployments {
			items = append(items, bson.M{"deploymentId": d.DeploymentID,
				"groupId":           mapper.Nullable(d.GroupID),
				"claimState":        d.ClaimState,
				"eligibilityStatus": d.EligibilityStatus,
				"membershipState":   d.MembershipState,
				"weightNumerator":   d.WeightNumerator,
				"weightDenominator": d.WeightDenominator,
				"shareNumerator":    d.ShareNumerator,
				"shareDenominator":  d.ShareDenominator})
		}
	}
	out["items"] = items
	return out, 200
}

func (s OperatorRegistry) ApplyAction(ctx context.Context, q p.OperatorActionRequest) (bson.M, int) {
	n, code := s.network(ctx)
	if code != 200 {
		return nil, code
	}
	defer n.Close()
	out, err := n.Apply(ctx, q)
	if err != nil {
		return nil, networkStatus(err)
	}
	r := out.Receipt
	return bson.M{"duplicate": out.Duplicate, "idempotencyKey": out.IdempotencyKey, "clientToken": mapper.Nullable(out.ClientToken), "receipt": bson.M{
		"auditIndex":              r.AuditIndex,
		"auditHash":               r.AuditHash,
		"previousAuditHash":       r.PreviousAuditHash,
		"actionId":                r.ActionID,
		"deploymentId":            r.DeploymentID,
		"subjectDeploymentId":     r.SubjectDeploymentID,
		"relatedDeploymentId":     mapper.Nullable(r.RelatedDeploymentID),
		"action":                  r.Action,
		"acceptedAt":              r.AcceptedAt,
		"claimState":              mapper.Nullable(r.ClaimState),
		"groupId":                 mapper.Nullable(r.GroupID),
		"linkId":                  mapper.Nullable(r.LinkID),
		"tokenId":                 mapper.Nullable(r.TokenID),
		"sourceClaimActionId":     mapper.Nullable(r.SourceClaimActionID),
		"sourcePrivateRecordHash": mapper.Nullable(r.SourcePrivateRecordHash),
		"tokenExpiresAt":          mapper.Nullable(r.TokenExpiresAt)}}, 200
}

func (s OperatorRegistry) Announcements(ctx context.Context, q registry.AnnouncementQuery) (bson.M, int) {
	n, code := s.network(ctx)
	if code != 200 {
		return nil, code
	}
	defer n.Close()
	page, err := n.Announcements(ctx, q)
	if err != nil {
		return nil, networkStatus(err)
	}
	return bson.M{"snapshot": page.Snapshot, "items": page.Items, "nextCursor": mapper.Nullable(page.NextCursor)}, 200
}
