// Registry v1 pins a subset of ISO 4217. The checkout currency table also
// includes historical and non-monetary codes that must not enter this ledger.
pub const RATE: i64 = 500;
pub const RULESET: &str = "net-captured-revenue-v1";
pub const MAX_MINOR: i64 = 9_000_000_000_000_000;
pub const MAX_PAYMENT_COUNT: i64 = 1_000_000_000_000;
pub fn digits(code: &str) -> Option<usize> {
    match code {
        "BIF" | "CLP" | "DJF" | "GNF" | "ISK" | "JPY" | "KMF" | "KRW" | "PYG" | "RWF" | "UGX"
        | "UYI" | "VND" | "VUV" | "XAF" | "XOF" | "XPF" => Some(0),
        "AED" | "AFN" | "ALL" | "AMD" | "ANG" | "AOA" | "ARS" | "AUD" | "AWG" | "AZN" | "BAM"
        | "BBD" | "BDT" | "BGN" | "BMD" | "BND" | "BOB" | "BOV" | "BRL" | "BSD" | "BTN" | "BWP"
        | "BYN" | "BZD" | "CAD" | "CDF" | "CHE" | "CHF" | "CHW" | "CNY" | "COP" | "COU" | "CRC"
        | "CUP" | "CVE" | "CZK" | "DKK" | "DOP" | "DZD" | "EGP" | "ERN" | "ETB" | "EUR" | "FJD"
        | "FKP" | "GBP" | "GEL" | "GHS" | "GIP" | "GMD" | "GTQ" | "GYD" | "HKD" | "HNL" | "HTG"
        | "HUF" | "IDR" | "ILS" | "INR" | "IRR" | "JMD" | "KES" | "KGS" | "KHR" | "KPW" | "KYD"
        | "KZT" | "LAK" | "LBP" | "LKR" | "LRD" | "LSL" | "MAD" | "MDL" | "MGA" | "MKD" | "MMK"
        | "MNT" | "MOP" | "MRU" | "MUR" | "MVR" | "MWK" | "MXN" | "MXV" | "MYR" | "MZN" | "NAD"
        | "NGN" | "NIO" | "NOK" | "NPR" | "NZD" | "PAB" | "PEN" | "PGK" | "PHP" | "PKR" | "PLN"
        | "QAR" | "RON" | "RSD" | "RUB" | "SAR" | "SBD" | "SCR" | "SDG" | "SEK" | "SGD" | "SHP"
        | "SLE" | "SOS" | "SRD" | "SSP" | "STN" | "SVC" | "SYP" | "SZL" | "THB" | "TJS" | "TMT"
        | "TOP" | "TRY" | "TTD" | "TWD" | "TZS" | "UAH" | "USD" | "USN" | "UYU" | "UZS" | "VED"
        | "VES" | "WST" | "XCD" | "XCG" | "YER" | "ZAR" | "ZMW" | "ZWG" => Some(2),
        "BHD" | "IQD" | "JOD" | "KWD" | "LYD" | "OMR" | "TND" => Some(3),
        "CLF" | "UYW" => Some(4),
        _ => None,
    }
}
pub fn commission(basis: i64) -> i64 {
    basis / 10000 * RATE + (basis % 10000) * RATE / 10000
}

use super::{Network, registry_local_store::valid_id, registry_preflight::VERSION};
use myscoutee_base::common::{
    bootstrap::Error,
    security::crypto::signatures::{canonical, sha256, utc_timestamp, valid_hash},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
pub const KIND: &str = "daily-revenue";
const PATH: &str = "/v1/revenue/batches";
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RevenueCurrency {
    pub currency_code: String,
    pub fraction_digits: i64,
    pub captured_minor: i64,
    pub refunded_minor: i64,
    pub net_minor: i64,
    pub commission_basis_minor: i64,
    pub estimated_commission_minor: i64,
    pub payment_count: i64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RevenueReceipt {
    pub ledger_index: i64,
    pub entry_hash: String,
    pub previous_entry_hash: String,
    pub batch_hash: String,
    pub kind: String,
    pub period: String,
    pub revision: i64,
    pub supersedes_batch_id: String,
    pub ruleset_version: String,
    pub commission_rate_basis_points: i64,
    pub currency_count: i64,
    pub accepted_at: String,
    pub checkpoint_date: String,
    pub registry_scope: String,
    pub registry_key_id: String,
    pub registry_public_key: String,
    pub signature: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RevenueBatchResponse {
    pub protocol_version: String,
    pub registry_scope: String,
    pub batch_id: String,
    pub deployment_id: String,
    pub idempotency_key: String,
    pub duplicate: bool,
    pub receipt: RevenueReceipt,
}

pub(crate) struct RevenueBatch {
    pub period: String,
    pub revision: i64,
    pub supersedes: String,
    pub key: String,
    pub currencies: Vec<RevenueCurrency>,
}

impl RevenueBatch {
    pub fn validate(&self) -> Result<(), Error> {
        if self.revision < 1
            || (if self.revision == 1 {
                !self.supersedes.is_empty()
            } else {
                !valid_id(&self.supersedes, "revbatch_")
            })
            || !(8..=128).contains(&self.key.len())
            || !self.key.bytes().all(|b| b.is_ascii_graphic())
            || self.currencies.len() > 32
        {
            return Err("invalid revenue batch".into());
        }
        let mut previous = "";
        for c in &self.currencies {
            if digits(&c.currency_code).map(|d| d as i64) != Some(c.fraction_digits)
                || c.currency_code.as_str() <= previous
                || !(0..=MAX_MINOR).contains(&c.captured_minor)
                || !(0..=c.captured_minor).contains(&c.refunded_minor)
                || c.net_minor != c.captured_minor - c.refunded_minor
                || c.commission_basis_minor != c.net_minor
                || c.estimated_commission_minor != commission(c.net_minor)
                || !(0..=MAX_PAYMENT_COUNT).contains(&c.payment_count)
            {
                return Err("invalid revenue amount".into());
            }
            previous = &c.currency_code;
        }
        Ok(())
    }
    pub fn hash(&self, aggregate: bool) -> Result<String, Error> {
        let rev = if aggregate { 1 } else { self.revision };
        let supersedes = if aggregate { "" } else { &self.supersedes };
        let mut data = canonical(
            true,
            &[
                "myscoutee-registry-revenue-batch-payload-v1",
                KIND,
                &self.period,
                &rev.to_string(),
                supersedes,
                RULESET,
                &RATE.to_string(),
                &self.currencies.len().to_string(),
            ],
        )?;
        for c in &self.currencies {
            data.extend(canonical(
                false,
                &[
                    &c.currency_code,
                    &c.fraction_digits.to_string(),
                    &c.captured_minor.to_string(),
                    &c.refunded_minor.to_string(),
                    &c.net_minor.to_string(),
                    &c.commission_basis_minor.to_string(),
                    &c.estimated_commission_minor.to_string(),
                    &c.payment_count.to_string(),
                ],
            )?);
        }
        Ok(sha256(&data))
    }
}

impl Network {
    pub(crate) fn revenue_key(&self, period: &str, revision: i64) -> Result<String, Error> {
        let hash = super::registry_enrollment::digest(&[
            "myscoutee-revenue-idempotency-v1",
            self.deployment_id(),
            period,
            &revision.to_string(),
        ])?;
        Ok(format!("revenue_{}", &hash[7..]))
    }
    pub(crate) fn sign_revenue(&self, q: &RevenueBatch, hash: &str) -> Result<Value, Error> {
        let body = json!({"deployment_id":self.deployment_id(),"kind":KIND,"period":q.period,"revision":q.revision,"supersedes_batch_id":q.supersedes,"ruleset_version":RULESET,"commission_rate_basis_points":RATE,"currencies":q.currencies});
        self.node
            .request(PATH, self.scope(), self.deployment_id(), &q.key, hash, body)
    }
    pub(crate) async fn submit_revenue(
        &self,
        q: &RevenueBatch,
        body: &Value,
    ) -> Result<RevenueBatchResponse, Error> {
        let b: RevenueBatchResponse = self.client.post(PATH, body).await?;
        let r = &b.receipt;
        if b.protocol_version != VERSION
            || b.registry_scope != self.scope()
            || b.deployment_id != self.deployment_id()
            || b.idempotency_key != q.key
            || !valid_id(&b.batch_id, "revbatch_")
            || r.registry_scope != self.scope()
            || r.ledger_index <= 0
            || r.kind != KIND
            || r.ruleset_version != RULESET
            || r.period != q.period
            || r.revision != q.revision
            || r.supersedes_batch_id != q.supersedes
            || r.commission_rate_basis_points != RATE
            || r.currency_count != q.currencies.len() as i64
            || Some(r.batch_hash.as_str()) != body["payload_hash"].as_str()
            || !valid_hash(&r.entry_hash)
            || !valid_hash(&r.previous_entry_hash)
            || utc_timestamp(&r.accepted_at)?.date().to_string() != r.checkpoint_date
            || r.registry_key_id != self.key_id()
            || r.registry_public_key
                != self
                    .state
                    .registration
                    .as_ref()
                    .unwrap()
                    .receipt
                    .registry_public_key
        {
            return Err("invalid revenue receipt".into());
        }
        let msg = canonical(
            true,
            &[
                "myscoutee-registry-revenue-receipt-v1",
                VERSION,
                self.scope(),
                &b.batch_id,
                self.deployment_id(),
                &r.ledger_index.to_string(),
                &r.entry_hash,
                &r.previous_entry_hash,
                &r.batch_hash,
                KIND,
                &r.period,
                &r.revision.to_string(),
                &r.supersedes_batch_id,
                RULESET,
                &RATE.to_string(),
                &r.currency_count.to_string(),
                &r.accepted_at,
                &r.checkpoint_date,
                &r.registry_key_id,
            ],
        )?;
        if !self.key.verify_base64(&msg, &r.signature)? {
            return Err("revenue signature".into());
        }
        Ok(b)
    }
}
