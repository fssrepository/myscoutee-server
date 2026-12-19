use super::{
    operator_registry::OperatorRegistry,
    operator_report_delivery::{
        Totals, duplicate, long, not_ready, receipt_fields, retryable, save_report,
    },
    operator_revenue::{DailyAmounts, daily_history},
};
use crate::domain::registry::{
    HTTPError, Network,
    registry_revenue::{self as protocol, RevenueBatch, RevenueCurrency},
};
use futures_util::TryStreamExt;
use mongodb::bson::{self, Bson, Document, doc, oid::ObjectId};
use myscoutee_base::{
    common::{bootstrap::Error, iso, parse_exact_instant},
    domain::chat::mapper::chat::text,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use time::{Date, Duration, OffsetDateTime};

pub(super) const COLLECTION: &str = "revenueReportOutbox";
const FIELDS: [&str; 8] = [
    "currencyCode",
    "fractionDigits",
    "capturedMinor",
    "refundedMinor",
    "netMinor",
    "commissionBasisMinor",
    "estimatedCommissionMinor",
    "paymentCount",
];

pub(super) fn currency_dtos(item: &Document) -> Value {
    Value::Array(
        item.get_array("currencies")
            .ok()
            .into_iter()
            .flatten()
            .filter_map(Bson::as_document)
            .map(|d| {
                let mut value = json!({});
                for k in FIELDS {
                    value[k] = json!(d.get(k));
                }
                value
            })
            .collect(),
    )
}
fn daily_rows(amounts: DailyAmounts) -> Vec<RevenueCurrency> {
    amounts
        .into_iter()
        .map(|(code, a)| {
            let net = a.captured - a.refunded;
            RevenueCurrency {
                fraction_digits: protocol::digits(&code).unwrap() as i64,
                currency_code: code,
                captured_minor: a.captured,
                refunded_minor: a.refunded,
                net_minor: net,
                commission_basis_minor: net,
                estimated_commission_minor: protocol::commission(net),
                payment_count: a.count,
            }
        })
        .collect()
}
fn stored(row: &RevenueCurrency) -> Document {
    doc! {"currencyCode":&row.currency_code,"fractionDigits":row.fraction_digits as i32,"capturedMinor":row.captured_minor,"refundedMinor":row.refunded_minor,
    "netMinor":row.net_minor,"commissionBasisMinor":row.commission_basis_minor,"estimatedCommissionMinor":row.estimated_commission_minor,"paymentCount":row.payment_count}
}
fn day(period: &str) -> Option<Date> {
    let date = parse_exact_instant(&format!("{period}T00:00:00Z"))?.date();
    (date.to_string() == period).then_some(date)
}

pub(super) fn validated(n: &Network, item: &Document) -> Result<RevenueBatch, Error> {
    let period = item.get_str("period")?;
    if long(item, "schemaVersion") != 1
        || text(item, "deploymentId") != n.deployment_id()
        || text(item, "registryScope") != n.scope()
        || text(item, "kind") != protocol::KIND
        || text(item, "rulesetVersion") != protocol::RULESET
        || long(item, "commissionRateBasisPoints") != protocol::RATE
        || day(period).is_none()
    {
        return Err("invalid revenue metadata".into());
    }
    let mut currencies = vec![];
    for row in item.get_array("currencies")? {
        let d = row.as_document().ok_or("revenue currency")?;
        currencies.push(RevenueCurrency {
            currency_code: d.get_str("currencyCode")?.to_owned(),
            fraction_digits: long(d, "fractionDigits"),
            captured_minor: long(d, "capturedMinor"),
            refunded_minor: long(d, "refundedMinor"),
            net_minor: long(d, "netMinor"),
            commission_basis_minor: long(d, "commissionBasisMinor"),
            estimated_commission_minor: long(d, "estimatedCommissionMinor"),
            payment_count: long(d, "paymentCount"),
        });
    }
    let q = RevenueBatch {
        period: period.to_owned(),
        revision: long(item, "revision"),
        supersedes: text(item, "supersedesBatchId").to_owned(),
        key: item.get_str("idempotencyKey")?.to_owned(),
        currencies,
    };
    q.validate()?;
    if q.hash(true)? != item.get_str("aggregateHash")?
        || q.hash(false)? != item.get_str("payloadHash")?
    {
        return Err("invalid revenue hash".into());
    }
    Ok(q)
}

impl OperatorRegistry<'_> {
    async fn materialize_revenue(&self, n: &Network, now: OffsetDateTime) -> Result<usize, Error> {
        let c = self.db.collection::<Document>(COLLECTION);
        let mut rows=c.find(doc!{"deploymentId":n.deployment_id()}).sort(doc!{"period":1,"revision":1}).projection(doc!{"period":1,"revision":1,"status":1,"acceptedResponse.batchId":1,"aggregateHash":1}).await?;
        let mut latest = BTreeMap::new();
        while let Some(row) = rows.try_next().await? {
            if let Some(date) = day(text(&row, "period")) {
                latest.insert(date, Some(row));
            }
        }
        let today = now.date();
        let yesterday = today - Duration::DAY;
        let mut history = daily_history(self.db, today).await?;
        let mut date = latest
            .keys()
            .chain(history.keys())
            .min()
            .copied()
            .unwrap_or(yesterday);
        let mut missing = 0;
        while date < today && missing < 31 {
            latest.entry(date).or_insert_with(|| {
                missing += 1;
                None
            });
            date += Duration::DAY;
        }
        latest.entry(yesterday).or_insert(None);
        let stamp = iso(now);
        let mut inserted = 0;
        for (date, previous) in latest {
            if previous
                .as_ref()
                .is_some_and(|p| text(p, "status") != "ACCEPTED")
            {
                continue;
            }
            let period = date.to_string();
            let revision = if let Some(row) = &previous {
                long(row, "revision")
                    .checked_add(1)
                    .ok_or("revenue revision")?
            } else {
                1
            };
            let currencies = daily_rows(history.remove(&date).unwrap_or_default());
            let mut q = RevenueBatch {
                period,
                revision,
                supersedes: String::new(),
                key: String::new(),
                currencies,
            };
            let aggregate = q.hash(true)?;
            if let Some(row) = previous {
                if text(&row, "aggregateHash") == aggregate {
                    continue;
                }
                q.supersedes = row
                    .get_document("acceptedResponse")?
                    .get_str("batchId")?
                    .to_owned();
            }
            q.key = n.revenue_key(&q.period, q.revision)?;
            q.validate()?;
            let hash = if revision == 1 {
                aggregate.clone()
            } else {
                q.hash(false)?
            };
            let stored_rows = q.currencies.iter().map(stored).collect::<Vec<_>>();
            let item = doc! {"_id":ObjectId::new(),"version":0_i64,"schemaVersion":1,"registryScope":n.scope(),"deploymentId":n.deployment_id(),"period":q.period,"revision":revision,"supersedesBatchId":q.supersedes,
            "kind":protocol::KIND,"rulesetVersion":protocol::RULESET,"commissionRateBasisPoints":protocol::RATE as i32,"currencies":stored_rows,"aggregateHash":aggregate,"payloadHash":hash,"idempotencyKey":q.key,
            "status":"PENDING","attemptCount":0,"createdAt":&stamp,"updatedAt":&stamp};
            match c.insert_one(item).await {
                Ok(_) => inserted += 1,
                Err(e) if duplicate(&e) => continue,
                Err(e) => return Err(e.into()),
            }
        }
        Ok(inserted)
    }

    async fn deliver_revenue(
        &self,
        n: &Network,
        mut item: Document,
        t: &mut Totals,
    ) -> Result<(), Error> {
        let attempt = || -> Result<_, Error> {
            let q = validated(n, &item)?;
            let request = n.sign_revenue(&q, item.get_str("payloadHash")?)?;
            let attempts = i32::try_from(long(&item, "attemptCount").max(0))?
                .checked_add(1)
                .ok_or("attempt count")?;
            Ok((q, request, attempts))
        };
        let Ok((q, request, attempts)) = attempt() else {
            return self
                .record_failure(
                    n,
                    COLLECTION,
                    &mut item,
                    "INVALID_REVENUE_OUTBOX_ITEM",
                    false,
                )
                .await;
        };
        let stamp = request["timestamp"].as_str().ok_or("missing timestamp")?;
        item.insert("lastAttempt",doc!{"timestamp":stamp,"nonce":request["nonce"].as_str(),"signature":request["signature"].as_str(),"persistedAt":stamp});
        item.insert("attemptCount", attempts);
        item.insert("updatedAt", stamp);
        item.remove("lastFailure");
        item.remove("nextRetryAt");
        if save_report(self.db, COLLECTION, &mut item).await.is_err() {
            return self
                .record_failure(
                    n,
                    COLLECTION,
                    &mut item,
                    "REVENUE_ATTEMPT_NOT_PERSISTED",
                    true,
                )
                .await;
        }
        t.submitted += 1;
        let b = match n.submit_revenue(&q, &request).await {
            Ok(b) => b,
            Err(e) => {
                let (code, retry) = if let Some(http) = e.downcast_ref::<HTTPError>() {
                    (http.code.as_str(), retryable(http.status))
                } else {
                    ("INVALID_REVENUE_RECEIPT", false)
                };
                return self
                    .record_failure(n, COLLECTION, &mut item, code, retry)
                    .await;
            }
        };
        item.insert(
            "acceptedResponse",
            receipt_fields(bson::to_document(&b)?, true)?,
        );
        item.insert("acceptedAt", b.receipt.accepted_at);
        item.insert("status", "ACCEPTED");
        item.insert("updatedAt", iso(OffsetDateTime::now_utc()));
        if save_report(self.db, COLLECTION, &mut item).await.is_err() {
            item.remove("acceptedResponse");
            item.remove("acceptedAt");
            item.insert("status", "PENDING");
            return self
                .record_failure(
                    n,
                    COLLECTION,
                    &mut item,
                    "REVENUE_ACCEPTANCE_NOT_PERSISTED",
                    true,
                )
                .await;
        }
        t.accepted += 1;
        Ok(())
    }

    fn revenue_status(&self, state: &str, code: &str, t: Totals) -> Value {
        let mut status = self.sync_status(state, code, t);
        if let Some(map) = status.as_object_mut() {
            if let Some(v) = map.remove("synchronizedAt") {
                map.insert("synchronizedAtIso".into(), v);
            }
            if code == "REVENUE_SYNCHRONIZED" {
                map.insert("code".into(), Value::Null);
            }
        }
        status
    }

    pub async fn synchronize_revenue(&self, force: bool) -> Value {
        static REPORTING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
        let Ok(_lock) = REPORTING.try_lock() else {
            return self.revenue_status("BUSY", "SYNCHRONIZATION_RUNNING", Totals::default());
        };
        let n = match self.reporting().await {
            Ok(n) => n,
            Err(code) => return self.revenue_status(not_ready(code), code, Totals::default()),
        };
        self.send_revenue(&n, force).await.unwrap_or_else(|_| {
            self.revenue_status("ERROR", "REVENUE_SYNCHRONIZATION_FAILED", Totals::default())
        })
    }
    async fn send_revenue(&self, n: &Network, force: bool) -> Result<Value, Error> {
        let mut t = Totals::default();
        for _ in 0..2 {
            t.materialized += self
                .materialize_revenue(n, OffsetDateTime::now_utc())
                .await?;
            let previous = t.accepted;
            for row in self
                .pending_reports(n, COLLECTION, force, usize::MAX)
                .await?
            {
                self.deliver_revenue(n, row, &mut t).await?;
            }
            if previous == t.accepted {
                break;
            }
        }
        self.count_reports(n, COLLECTION, &mut t).await?;
        let (state, code) = if t.blocked > 0 {
            ("BLOCKED", "REVENUE_OUTBOX_BLOCKED")
        } else if t.pending > 0 {
            ("PENDING", "REVENUE_DELIVERY_PENDING")
        } else {
            ("SYNCHRONIZED", "REVENUE_SYNCHRONIZED")
        };
        Ok(self.revenue_status(state, code, t))
    }
}
