package registry

import (
	"context"
	"math/big"
	"regexp"

	"github.com/fssrepository/myscoutee-base/server/go/common/security/crypto"
	p "github.com/fssrepository/myscoutee-registry/registry/protocol"
)

var settlementID = regexp.MustCompile("^stl_[0-9a-f]{32}$")

func ValidSettlementQuery(q p.SettlementQueryRequest) bool {
	if _, ok := p.ISO4217FractionDigits(q.CurrencyCode); q.CurrencyCode != "" && !ok {
		return false
	}
	for _, period := range []string{q.FromPeriod, q.ThroughPeriod, q.AfterPeriod} {
		if period != "" && !periodPattern.MatchString(period) {
			return false
		}
	}
	return q.Limit > 0 && q.Limit <= p.SettlementMaximumQueryLimit && (q.ThroughPeriod == "" || q.FromPeriod <= q.ThroughPeriod) &&
		(q.AfterPeriod == "" && q.AfterSettlementID == "" || q.AfterPeriod != "" && settlementID.MatchString(q.AfterSettlementID))
}

func growth(previous, current int64) int64 {
	if previous == 0 {
		if current == 0 {
			return 0
		}
		return p.SettlementMaximumGrowthBasisPoints
	}
	if current >= 3*previous {
		return p.SettlementMaximumGrowthBasisPoints
	}
	// Clamp before multiplication. The remaining delta may still exceed int64
	// when scaled, so perform the signed division with exact integers.
	v := new(big.Int).Mul(big.NewInt(current-previous), big.NewInt(10000))
	return v.Quo(v, big.NewInt(previous)).Int64()
}
func validValuation(r p.SettlementHistoryItem) bool {
	for _, amount := range []int64{r.NetworkPoolMinor, r.NetworkPoolAllocationMinor, r.TTMCommissionBasisMinor, r.TTMNetworkCommissionPoolMinor, r.IndicativeNetworkValueMinor, r.IndicativeValueAllocationMinor, r.RecentThreeMonthAverageMinor, r.PriorThreeMonthAverageMinor, r.EarlierThreeMonthAverageMinor} {
		if !p.SettlementMinorAmountIsSafe(amount) {
			return false
		}
	}
	if r.ValuationRulesetVersion != p.SettlementValuationRulesetVersion || !r.ValuationIsNonBinding || r.NetworkPoolAllocationMinor > r.NetworkPoolMinor || r.IndicativeValueAllocationMinor > r.IndicativeNetworkValueMinor ||
		r.BaseValuationMultiplierBasisPoints < p.SettlementMinimumBaseValuationMultiplierBasisPoints || r.BaseValuationMultiplierBasisPoints > p.SettlementMaximumBaseValuationMultiplierBasisPoints {
		return false
	}
	prior := growth(r.EarlierThreeMonthAverageMinor, r.PriorThreeMonthAverageMinor)
	recent := growth(r.PriorThreeMonthAverageMinor, r.RecentThreeMonthAverageMinor)
	acceleration := max(p.SettlementMinimumAccelerationBasisPoints, min(p.SettlementMaximumAccelerationBasisPoints, recent-prior))
	adjustment := max(p.SettlementMinimumValuationAdjustmentBasisPoints, min(p.SettlementMaximumValuationAdjustmentBasisPoints, recent/p.SettlementAccelerationAdjustmentDivisor+acceleration/p.SettlementAccelerationAdjustmentDivisor))
	multiplier := r.BaseValuationMultiplierBasisPoints * (10000 + adjustment) / 10000
	basis := r.TTMCommissionBasisMinor
	return r.PriorGrowthBasisPoints == prior && r.RecentGrowthBasisPoints == recent && r.AccelerationBasisPoints == acceleration && r.ValuationAdjustmentBasisPoints == adjustment && r.EffectiveValuationMultiplierBasisPoints == multiplier &&
		r.TTMNetworkCommissionPoolMinor == p.RevenueCommissionMinor(basis) && r.IndicativeNetworkValueMinor == (basis/10000)*multiplier+(basis%10000)*multiplier/10000
}

func validShare(num, den string) bool {
	if !rational(num, den) {
		return false
	}
	a, ok := new(big.Int).SetString(num, 10)
	b, valid := new(big.Int).SetString(den, 10)
	return ok && valid && a.Cmp(b) <= 0 && new(big.Int).GCD(nil, nil, a, b).Cmp(big.NewInt(1)) == 0
}

func validSettlement(q p.SettlementQueryRequest, r p.SettlementHistoryItem) bool {
	digits, ok := p.ISO4217FractionDigits(r.CurrencyCode)
	return ok && digits == r.FractionDigits && settlementID.MatchString(r.SettlementID) && periodPattern.MatchString(r.Period) &&
		(q.CurrencyCode == "" || q.CurrencyCode == r.CurrencyCode) && r.Period >= q.FromPeriod && (q.ThroughPeriod == "" || r.Period <= q.ThroughPeriod) &&
		(q.AfterPeriod == "" || r.Period < q.AfterPeriod || r.Period == q.AfterPeriod && r.SettlementID > q.AfterSettlementID) &&
		(r.Revision == 1 && r.SupersedesSettlementID == "" || r.Revision > 1 && settlementID.MatchString(r.SupersedesSettlementID)) &&
		r.BeneficiaryType == p.SettlementBeneficiaryOperator && groupPattern.MatchString(r.BeneficiaryID) && validShare(r.ShareNumerator, r.ShareDenominator) &&
		r.ThroughLedgerIndex > 0 && r.ThroughAuditIndex >= 0 && r.ThroughReviewIndex >= 0 && r.ThroughEligibilityIndex >= 0 &&
		crypto.ValidHash(r.SourceFingerprint) && crypto.ValidHash(r.SettlementHash) && utc(r.AcceptedAt) && validValuation(r)
}

// One settlement can contain more than one operator group allocation.
func metadata(item p.SettlementHistoryItem) p.SettlementHistoryItem {
	item.BeneficiaryID, item.ShareNumerator, item.ShareDenominator = "", "", ""
	item.NetworkPoolAllocationMinor, item.IndicativeValueAllocationMinor = 0, 0
	return item
}
func validSettlementPage(q p.SettlementQueryRequest, out p.SettlementQueryResponse) bool {
	seen := map[[2]string]bool{}
	ids := map[string]bool{}
	current := map[[2]string]bool{}
	var prev p.SettlementHistoryItem
	for _, item := range out.Items {
		key := [2]string{item.SettlementID, item.BeneficiaryID}
		if seen[key] || !validSettlement(q, item) {
			return false
		}
		seen[key] = true
		if item.SettlementID == prev.SettlementID {
			if metadata(item) != metadata(prev) {
				return false
			}
		} else {
			revision := [2]string{item.Period, item.CurrencyCode}
			if ids[item.SettlementID] || !q.IncludeSuperseded && current[revision] || prev.Period != "" && (item.Period > prev.Period || item.Period == prev.Period && item.SettlementID <= prev.SettlementID) {
				return false
			}
			ids[item.SettlementID] = true
			current[revision] = true
		}
		prev = item
	}
	if len(ids) > q.Limit {
		return false
	}
	return out.NextAfterPeriod == "" && out.NextAfterSettlementID == "" || len(ids) == q.Limit && out.NextAfterPeriod == prev.Period && out.NextAfterSettlementID == prev.SettlementID
}

func (n *Network) Settlements(ctx context.Context, q p.SettlementQueryRequest) (p.SettlementQueryResponse, error) {
	var response p.SettlementQueryResponse
	q.ProtocolVersion, q.DeploymentID, q.RegistryScope = p.Version, n.DeploymentID(), n.Scope()
	q.QueryID = randomToken("query_")
	q.PayloadHash = p.Digest(p.SettlementQueryPayload(q))
	q.Timestamp, q.Nonce, q.Signature = n.signer.signedRequest(p.SettlementQueryPath, n.Scope(), n.DeploymentID(), q.QueryID, q.PayloadHash)
	message := p.CanonicalRequest("POST", p.SettlementQueryPath, p.Version, n.Scope(), n.DeploymentID(), q.Timestamp, q.Nonce, q.QueryID, q.PayloadHash)
	if err := n.request(ctx, p.SettlementQueryPath, q, &response); err != nil {
		return response, err
	}
	if response.Items == nil || response.ProtocolVersion != p.Version || response.RegistryScope != n.Scope() || response.DeploymentID != n.DeploymentID() ||
		response.QueryID != q.QueryID || response.QueryHash != p.Digest(message) || response.ItemsHash != p.SettlementHistoryItemsHash(response.Items) ||
		response.RegistryKeyID != n.keyID() || response.RegistryPublicKey != n.state.Registration.Receipt.RegistryPublicKey || !utc(response.GeneratedAt) ||
		!n.signed(p.SettlementQueryResponseMessage(response), response.Signature) || !validSettlementPage(q, response) {
		return response, ErrProtocol
	}
	return response, nil
}
