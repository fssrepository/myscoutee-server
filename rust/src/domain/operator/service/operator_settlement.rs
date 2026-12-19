use super::{operator_registry::OperatorRegistry, operator_report_delivery::not_ready};
use crate::domain::registry::{HTTPError, registry_settlement::SettlementQuery};
use axum::http::StatusCode;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Query {
    currency_code: String,
    from_period: String,
    through_period: String,
    include_superseded: String,
    limit: Option<usize>,
    after_period: String,
    after_settlement_id: String,
}

impl OperatorRegistry<'_> {
    pub async fn settlements(&self, args: Query) -> Result<Value, StatusCode> {
        let include = match args.include_superseded.to_ascii_lowercase().as_str() {
            "true" | "1" | "on" | "yes" => true,
            "false" | "0" | "off" | "no" | "" => false,
            _ => return Err(StatusCode::BAD_REQUEST),
        };
        let query = SettlementQuery {
            currency: &args.currency_code,
            from: &args.from_period,
            through: &args.through_period,
            include,
            limit: args.limit.unwrap_or(20),
            after: &args.after_period,
            after_id: &args.after_settlement_id,
        };
        if !query.valid() {
            return Err(StatusCode::BAD_REQUEST);
        }
        let n = self.reporting().await.map_err(|code| {
            if not_ready(code) == "BLOCKED" {
                StatusCode::SERVICE_UNAVAILABLE
            } else {
                StatusCode::CONFLICT
            }
        })?;
        let out = n.settlements(&query).await.map_err(|e| {
            if e.downcast_ref::<HTTPError>()
                .is_some_and(|h| (400..500).contains(&h.status))
            {
                StatusCode::CONFLICT
            } else {
                StatusCode::BAD_GATEWAY
            }
        })?;
        let items=out.items.into_iter().map(|r|json!({
 "settlementId":r.settlement_id,
"period":r.period,
"currencyCode":r.currency_code,
"fractionDigits":r.fraction_digits,
"revision":r.revision,
"supersedesSettlementId":r.supersedes_settlement_id,
"beneficiaryType":r.beneficiary_type,
"beneficiaryId":r.beneficiary_id,
"shareNumerator":r.share_numerator,
"shareDenominator":r.share_denominator,
"networkPoolMinor":r.network_pool_minor,
"networkPoolAllocationMinor":r.network_pool_allocation_minor,
"ttmCommissionBasisMinor":r.ttm_commission_basis_minor,
"ttmNetworkCommissionPoolMinor":r.ttm_network_commission_pool_minor,
"indicativeNetworkValueMinor":r.indicative_network_value_minor,
"indicativeValueAllocationMinor":r.indicative_value_allocation_minor,
"valuationRulesetVersion":r.valuation_ruleset_version,
"baseValuationMultiplierBasisPoints":r.base_valuation_multiplier_basis_points,
"recentThreeMonthAverageMinor":r.recent_three_month_average_minor,
"priorThreeMonthAverageMinor":r.prior_three_month_average_minor,
"earlierThreeMonthAverageMinor":r.earlier_three_month_average_minor,
"recentGrowthBasisPoints":r.recent_growth_basis_points,
"priorGrowthBasisPoints":r.prior_growth_basis_points,
"accelerationBasisPoints":r.acceleration_basis_points,
"valuationAdjustmentBasisPoints":r.valuation_adjustment_basis_points,
"effectiveValuationMultiplierBasisPoints":r.effective_valuation_multiplier_basis_points,
"valuationIsNonBinding":r.valuation_is_non_binding,
"throughLedgerIndex":r.through_ledger_index,
"throughAuditIndex":r.through_audit_index,
"throughReviewIndex":r.through_review_index,
"throughEligibilityIndex":r.through_eligibility_index,
"sourceFingerprint":r.source_fingerprint,
"settlementHash":r.settlement_hash,
"acceptedAtIso":r.accepted_at,
 })).collect::<Vec<_>>();
        Ok(
            json!({"items":items,"nextAfterPeriod":out.next_after_period,"nextAfterSettlementId":out.next_after_settlement_id,"generatedAtIso":out.generated_at}),
        )
    }
}
