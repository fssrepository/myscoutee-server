use super::{
    Network,
    registry_local_store::{period, token, valid_id},
    registry_operator_network::rational,
    registry_preflight::VERSION,
    registry_revenue::{commission, digits},
};
use myscoutee_base::common::{
    bootstrap::Error,
    iso,
    security::crypto::signatures::{canonical, sha256, utc_timestamp, valid_hash},
};
use num_bigint::BigUint;
use num_integer::Integer;
use serde::Deserialize;
use serde_json::json;
use std::collections::HashSet;
use time::OffsetDateTime;

const PATH: &str = "/v1/settlements/query";
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(crate) struct SettlementHistoryItem {
    pub settlement_id: String,
    pub period: String,
    pub currency_code: String,
    pub fraction_digits: i64,
    pub revision: i64,
    #[serde(default)]
    pub supersedes_settlement_id: String,
    pub beneficiary_type: String,
    pub beneficiary_id: String,
    pub share_numerator: String,
    pub share_denominator: String,
    pub network_pool_minor: i64,
    pub network_pool_allocation_minor: i64,
    pub ttm_commission_basis_minor: i64,
    pub ttm_network_commission_pool_minor: i64,
    pub indicative_network_value_minor: i64,
    pub indicative_value_allocation_minor: i64,
    pub valuation_ruleset_version: String,
    pub base_valuation_multiplier_basis_points: i64,
    pub recent_three_month_average_minor: i64,
    pub prior_three_month_average_minor: i64,
    pub earlier_three_month_average_minor: i64,
    pub recent_growth_basis_points: i64,
    pub prior_growth_basis_points: i64,
    pub acceleration_basis_points: i64,
    pub valuation_adjustment_basis_points: i64,
    pub effective_valuation_multiplier_basis_points: i64,
    pub valuation_is_non_binding: bool,
    pub through_ledger_index: i64,
    pub through_audit_index: i64,
    pub through_review_index: i64,
    pub through_eligibility_index: i64,
    pub source_fingerprint: String,
    pub settlement_hash: String,
    pub accepted_at: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(crate) struct SettlementQueryResponse {
    pub protocol_version: String,
    pub registry_scope: String,
    pub deployment_id: String,
    pub query_id: String,
    pub query_hash: String,
    pub items_hash: String,
    pub items: Vec<SettlementHistoryItem>,
    #[serde(default)]
    pub next_after_period: String,
    #[serde(default)]
    pub next_after_settlement_id: String,
    pub generated_at: String,
    pub registry_key_id: String,
    pub registry_public_key: String,
    pub signature: String,
}

pub(crate) struct SettlementQuery<'a> {
    pub currency: &'a str,
    pub from: &'a str,
    pub through: &'a str,
    pub limit: usize,
    pub include: bool,
    pub after: &'a str,
    pub after_id: &'a str,
}

impl SettlementQuery<'_> {
    pub fn valid(&self) -> bool {
        (self.currency.is_empty() || digits(self.currency).is_some())
            && [self.from, self.through, self.after]
                .iter()
                .all(|v| v.is_empty() || period(v))
            && (self.through.is_empty() || self.from <= self.through)
            && (1..=100).contains(&self.limit)
            && (if self.after.is_empty() {
                self.after_id.is_empty()
            } else {
                valid_id(self.after_id, "stl_")
            })
    }
}

fn growth(previous: i64, current: i64) -> i64 {
    if previous == 0 {
        return if current == 0 { 0 } else { 20000 };
    }
    ((i128::from(current - previous) * 10000 / i128::from(previous)).clamp(-10000, 20000)) as i64
}
fn valuation(r: &SettlementHistoryItem) -> bool {
    if ![
        r.network_pool_minor,
        r.network_pool_allocation_minor,
        r.ttm_commission_basis_minor,
        r.ttm_network_commission_pool_minor,
        r.indicative_network_value_minor,
        r.indicative_value_allocation_minor,
        r.recent_three_month_average_minor,
        r.prior_three_month_average_minor,
        r.earlier_three_month_average_minor,
    ]
    .into_iter()
    .all(|v| (0..=9_007_199_254_740_991).contains(&v))
        || r.valuation_ruleset_version != "three-month-acceleration-valuation-v1"
        || !r.valuation_is_non_binding
        || r.network_pool_allocation_minor > r.network_pool_minor
        || r.indicative_value_allocation_minor > r.indicative_network_value_minor
        || !(1000..=100000).contains(&r.base_valuation_multiplier_basis_points)
    {
        return false;
    }
    let prior = growth(
        r.earlier_three_month_average_minor,
        r.prior_three_month_average_minor,
    );
    let recent = growth(
        r.prior_three_month_average_minor,
        r.recent_three_month_average_minor,
    );
    let acceleration = (recent - prior).clamp(-10000, 10000);
    let adjustment = (recent / 4 + acceleration / 4).clamp(-2500, 2500);
    let multiplier = r.base_valuation_multiplier_basis_points * (10000 + adjustment) / 10000;
    r.prior_growth_basis_points == prior
        && r.recent_growth_basis_points == recent
        && r.acceleration_basis_points == acceleration
        && r.valuation_adjustment_basis_points == adjustment
        && r.effective_valuation_multiplier_basis_points == multiplier
        && r.ttm_network_commission_pool_minor == commission(r.ttm_commission_basis_minor)
        && i128::from(r.indicative_network_value_minor)
            == i128::from(r.ttm_commission_basis_minor) * i128::from(multiplier) / 10000
}
fn share(num: &str, den: &str) -> bool {
    if !rational(num, den) {
        return false;
    }
    let (Ok(a), Ok(b)) = (num.parse::<BigUint>(), den.parse::<BigUint>()) else {
        return false;
    };
    a <= b && a.gcd(&b) == BigUint::from(1u8)
}
fn valid(q: &SettlementQuery<'_>, r: &SettlementHistoryItem) -> bool {
    let month = r.period.as_str();
    digits(&r.currency_code).is_some_and(|d| d as i64 == r.fraction_digits)
        && valid_id(&r.settlement_id, "stl_")
        && period(month)
        && (q.currency.is_empty() || q.currency == r.currency_code)
        && month >= q.from
        && (q.through.is_empty() || month <= q.through)
        && (q.after.is_empty()
            || month < q.after
            || month == q.after && r.settlement_id.as_str() > q.after_id)
        && (r.revision == 1 && r.supersedes_settlement_id.is_empty()
            || r.revision > 1 && valid_id(&r.supersedes_settlement_id, "stl_"))
        && r.beneficiary_type == "OPERATOR_GROUP"
        && valid_id(&r.beneficiary_id, "opg_")
        && share(&r.share_numerator, &r.share_denominator)
        && r.through_ledger_index > 0
        && r.through_audit_index >= 0
        && r.through_review_index >= 0
        && r.through_eligibility_index >= 0
        && valid_hash(&r.source_fingerprint)
        && valid_hash(&r.settlement_hash)
        && utc_timestamp(&r.accepted_at).is_ok()
        && valuation(r)
}
fn same_metadata(a: &SettlementHistoryItem, b: &SettlementHistoryItem) -> bool {
    a.settlement_id == b.settlement_id
        && a.period == b.period
        && a.currency_code == b.currency_code
        && a.fraction_digits == b.fraction_digits
        && a.revision == b.revision
        && a.supersedes_settlement_id == b.supersedes_settlement_id
        && a.network_pool_minor == b.network_pool_minor
        && a.ttm_commission_basis_minor == b.ttm_commission_basis_minor
        && a.ttm_network_commission_pool_minor == b.ttm_network_commission_pool_minor
        && a.indicative_network_value_minor == b.indicative_network_value_minor
        && a.valuation_ruleset_version == b.valuation_ruleset_version
        && a.base_valuation_multiplier_basis_points == b.base_valuation_multiplier_basis_points
        && a.recent_three_month_average_minor == b.recent_three_month_average_minor
        && a.prior_three_month_average_minor == b.prior_three_month_average_minor
        && a.earlier_three_month_average_minor == b.earlier_three_month_average_minor
        && a.recent_growth_basis_points == b.recent_growth_basis_points
        && a.prior_growth_basis_points == b.prior_growth_basis_points
        && a.acceleration_basis_points == b.acceleration_basis_points
        && a.valuation_adjustment_basis_points == b.valuation_adjustment_basis_points
        && a.effective_valuation_multiplier_basis_points
            == b.effective_valuation_multiplier_basis_points
        && a.valuation_is_non_binding == b.valuation_is_non_binding
        && a.through_ledger_index == b.through_ledger_index
        && a.through_audit_index == b.through_audit_index
        && a.through_review_index == b.through_review_index
        && a.through_eligibility_index == b.through_eligibility_index
        && a.source_fingerprint == b.source_fingerprint
        && a.settlement_hash == b.settlement_hash
        && a.accepted_at == b.accepted_at
}
fn page_valid(q: &SettlementQuery<'_>, out: &SettlementQueryResponse) -> bool {
    let (mut ids, mut seen, mut current) = (HashSet::new(), HashSet::new(), HashSet::new());
    let mut previous: Option<&SettlementHistoryItem> = None;
    for r in &out.items {
        if !valid(q, r) || !seen.insert((&r.settlement_id, &r.beneficiary_id)) {
            return false;
        }
        if let Some(p) = previous.filter(|p| p.settlement_id == r.settlement_id) {
            if !same_metadata(p, r) {
                return false;
            }
        } else if !ids.insert(&r.settlement_id)
            || !q.include && !current.insert((&r.period, &r.currency_code))
            || previous.is_some_and(|p| {
                r.period > p.period || r.period == p.period && r.settlement_id <= p.settlement_id
            })
        {
            return false;
        }
        previous = Some(r);
    }
    ids.len() <= q.limit
        && (out.next_after_period.is_empty() && out.next_after_settlement_id.is_empty()
            || ids.len() == q.limit
                && previous.is_some_and(|r| {
                    r.period == out.next_after_period
                        && r.settlement_id == out.next_after_settlement_id
                }))
}

fn items_hash(items: &[SettlementHistoryItem]) -> Result<String, Error> {
    let mut data = canonical(
        false,
        &[
            "myscoutee-registry-settlement-history-items-v1",
            &items.len().to_string(),
        ],
    )?;
    for item in items {
        data.extend(canonical(
            true,
            &[
                &item.settlement_id,
                &item.period,
                &item.currency_code,
                &item.fraction_digits.to_string(),
                &item.revision.to_string(),
                &item.supersedes_settlement_id,
                &item.beneficiary_type,
                &item.beneficiary_id,
                &item.share_numerator,
                &item.share_denominator,
                &item.network_pool_minor.to_string(),
                &item.network_pool_allocation_minor.to_string(),
                &item.ttm_commission_basis_minor.to_string(),
                &item.ttm_network_commission_pool_minor.to_string(),
                &item.indicative_network_value_minor.to_string(),
                &item.indicative_value_allocation_minor.to_string(),
                &item.valuation_ruleset_version,
                &item.base_valuation_multiplier_basis_points.to_string(),
                &item.recent_three_month_average_minor.to_string(),
                &item.prior_three_month_average_minor.to_string(),
                &item.earlier_three_month_average_minor.to_string(),
                &item.recent_growth_basis_points.to_string(),
                &item.prior_growth_basis_points.to_string(),
                &item.acceleration_basis_points.to_string(),
                &item.valuation_adjustment_basis_points.to_string(),
                &item.effective_valuation_multiplier_basis_points.to_string(),
                &item.valuation_is_non_binding.to_string(),
                &item.through_ledger_index.to_string(),
                &item.through_audit_index.to_string(),
                &item.through_review_index.to_string(),
                &item.through_eligibility_index.to_string(),
                &item.source_fingerprint,
                &item.settlement_hash,
                &item.accepted_at,
            ],
        )?);
    }
    Ok(sha256(&data))
}

impl Network {
    pub(crate) async fn settlements(
        &self,
        q: &SettlementQuery<'_>,
    ) -> Result<SettlementQueryResponse, Error> {
        let id = token("query_")?;
        let nonce = token("nonce_")?;
        let timestamp = iso(OffsetDateTime::now_utc());
        let hash = sha256(&canonical(
            true,
            &[
                "myscoutee-registry-settlement-query-payload-v1",
                q.currency,
                q.from,
                q.through,
                &q.include.to_string(),
                &q.limit.to_string(),
                q.after,
                q.after_id,
            ],
        )?);
        let message = canonical(
            false,
            &[
                "myscoutee-registry-request-v1",
                "POST",
                PATH,
                VERSION,
                self.scope(),
                self.deployment_id(),
                &timestamp,
                &nonce,
                &id,
                &hash,
            ],
        )?;
        let body = json!({"protocol_version":VERSION,"registry_scope":self.scope(),"deployment_id":self.deployment_id(),"timestamp":timestamp,"nonce":nonce,"query_id":id,"currency_code":q.currency,"from_period":q.from,"through_period":q.through,"include_superseded":q.include,"limit":q.limit,"after_period":q.after,"after_settlement_id":q.after_id,"payload_hash":hash,"signature":self.node.sign(&message)});
        let out: SettlementQueryResponse = self.client.post(PATH, &body).await?;
        if out.protocol_version != VERSION
            || out.registry_scope != self.scope()
            || out.deployment_id != self.deployment_id()
            || out.query_id != id
            || out.query_hash != sha256(&message)
            || out.items_hash != items_hash(&out.items)?
            || out.registry_key_id != self.key_id()
            || out.registry_public_key
                != self
                    .state
                    .registration
                    .as_ref()
                    .unwrap()
                    .receipt
                    .registry_public_key
            || utc_timestamp(&out.generated_at).is_err()
        {
            return Err("settlement query".into());
        }
        let signed = canonical(
            true,
            &[
                "myscoutee-registry-settlement-query-response-v1",
                VERSION,
                self.scope(),
                self.deployment_id(),
                &id,
                &out.query_hash,
                &out.items_hash,
                &out.next_after_period,
                &out.next_after_settlement_id,
                &out.generated_at,
                self.key_id(),
            ],
        )?;
        if !self.key.verify_base64(&signed, &out.signature)? || !page_valid(q, &out) {
            return Err("settlement page".into());
        }
        Ok(out)
    }
}
