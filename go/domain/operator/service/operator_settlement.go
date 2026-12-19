package service

import (
	"context"
	"errors"
	p "github.com/fssrepository/myscoutee-registry/registry/protocol"
	"github.com/fssrepository/myscoutee-server/go/domain/registry"
	"go.mongodb.org/mongo-driver/v2/bson"
	"net/url"
	"strconv"
	"strings"
)

func (s OperatorRegistry) Settlements(ctx context.Context, params url.Values) (bson.M, int) {
	q := p.SettlementQueryRequest{CurrencyCode: params.Get("currencyCode"), FromPeriod: params.Get("fromPeriod"), ThroughPeriod: params.Get("throughPeriod"), AfterPeriod: params.Get("afterPeriod"), AfterSettlementID: params.Get("afterSettlementId"), Limit: 20}
	switch strings.ToLower(params.Get("includeSuperseded")) {
	case "true", "1", "on", "yes":
		q.IncludeSuperseded = true
	case "false", "0", "off", "no", "":
	default:
		return nil, 400
	}
	if raw := params.Get("limit"); raw != "" {
		v, e := strconv.Atoi(raw)
		if e != nil {
			return nil, 400
		}
		q.Limit = v
	}
	if !registry.ValidSettlementQuery(q) {
		return nil, 400
	}
	n, code := s.reporting(ctx)
	if code != "" {
		if reportNotReady(code) == "BLOCKED" {
			return nil, 503
		}
		return nil, 409
	}
	defer n.Close()
	page, err := n.Settlements(ctx, q)
	if err != nil {
		if http, ok := errors.AsType[*registry.HTTPError](err); ok && http.Status >= 400 && http.Status < 500 {
			return nil, 409
		}
		return nil, 502
	}
	items := make([]bson.M, 0, len(page.Items))
	for _, r := range page.Items {
		items = append(items, bson.M{
			"settlementId":                            r.SettlementID,
			"period":                                  r.Period,
			"currencyCode":                            r.CurrencyCode,
			"fractionDigits":                          r.FractionDigits,
			"revision":                                r.Revision,
			"supersedesSettlementId":                  r.SupersedesSettlementID,
			"beneficiaryType":                         r.BeneficiaryType,
			"beneficiaryId":                           r.BeneficiaryID,
			"shareNumerator":                          r.ShareNumerator,
			"shareDenominator":                        r.ShareDenominator,
			"networkPoolMinor":                        r.NetworkPoolMinor,
			"networkPoolAllocationMinor":              r.NetworkPoolAllocationMinor,
			"ttmCommissionBasisMinor":                 r.TTMCommissionBasisMinor,
			"ttmNetworkCommissionPoolMinor":           r.TTMNetworkCommissionPoolMinor,
			"indicativeNetworkValueMinor":             r.IndicativeNetworkValueMinor,
			"indicativeValueAllocationMinor":          r.IndicativeValueAllocationMinor,
			"valuationRulesetVersion":                 r.ValuationRulesetVersion,
			"baseValuationMultiplierBasisPoints":      r.BaseValuationMultiplierBasisPoints,
			"recentThreeMonthAverageMinor":            r.RecentThreeMonthAverageMinor,
			"priorThreeMonthAverageMinor":             r.PriorThreeMonthAverageMinor,
			"earlierThreeMonthAverageMinor":           r.EarlierThreeMonthAverageMinor,
			"recentGrowthBasisPoints":                 r.RecentGrowthBasisPoints,
			"priorGrowthBasisPoints":                  r.PriorGrowthBasisPoints,
			"accelerationBasisPoints":                 r.AccelerationBasisPoints,
			"valuationAdjustmentBasisPoints":          r.ValuationAdjustmentBasisPoints,
			"effectiveValuationMultiplierBasisPoints": r.EffectiveValuationMultiplierBasisPoints,
			"valuationIsNonBinding":                   r.ValuationIsNonBinding,
			"throughLedgerIndex":                      r.ThroughLedgerIndex,
			"throughAuditIndex":                       r.ThroughAuditIndex,
			"throughReviewIndex":                      r.ThroughReviewIndex,
			"throughEligibilityIndex":                 r.ThroughEligibilityIndex,
			"sourceFingerprint":                       r.SourceFingerprint,
			"settlementHash":                          r.SettlementHash,
			"acceptedAtIso":                           r.AcceptedAt,
		})
	}
	return bson.M{"items": items, "nextAfterPeriod": page.NextAfterPeriod, "nextAfterSettlementId": page.NextAfterSettlementID, "generatedAtIso": page.GeneratedAt}, 200
}
