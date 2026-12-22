use super::{
    operator_qualified_mau_report as mau, operator_registry::OperatorRegistry,
    operator_revenue_report as revenue,
};
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ReportKind {
    Measurement,
    Revenue,
}
impl ReportKind {
    fn collection(self) -> &'static str {
        match self {
            Self::Measurement => mau::COLLECTION,
            Self::Revenue => revenue::COLLECTION,
        }
    }
}
use crate::domain::registry::{HTTPError, Network};
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    Database, IndexModel,
    bson::{Bson, Document, doc, oid::ObjectId},
    options::IndexOptions,
};
use myscoutee_base::{
    common::{bootstrap::Error, iso, parse_exact_instant},
    domain::chat::mapper::chat::text,
};
use serde_json::{Value, json};

use time::{Duration, OffsetDateTime};

// The registry signs snake_case wire fields. Spring Data stores the corresponding
// Java record component names, including the nested receipt, in camelCase.
pub(super) fn receipt_fields(mut b: Document, store: bool) -> Result<Document, Error> {
    fn rename(d: &mut Document, names: &[(&str, &str)], store: bool) {
        for &(wire, field) in names {
            let (from, to) = if store { (wire, field) } else { (field, wire) };
            if let Some(value) = d.remove(from) {
                d.insert(to, value);
            }
        }
    }
    rename(
        &mut b,
        &[
            ("protocol_version", "protocolVersion"),
            ("registry_scope", "registryScope"),
            ("batch_id", "batchId"),
            ("deployment_id", "deploymentId"),
            ("idempotency_key", "idempotencyKey"),
        ],
        store,
    );
    rename(
        b.get_document_mut("receipt")?,
        &[
            ("ledger_index", "ledgerIndex"),
            ("entry_hash", "entryHash"),
            ("previous_entry_hash", "previousEntryHash"),
            ("batch_hash", "batchHash"),
            ("ruleset_version", "rulesetVersion"),
            ("qualified_mau_count", "qualifiedMauCount"),
            ("commitment_hash", "commitmentHash"),
            ("supersedes_batch_id", "supersedesBatchId"),
            ("accepted_at", "acceptedAt"),
            ("checkpoint_date", "checkpointDate"),
            ("registry_scope", "registryScope"),
            ("registry_key_id", "registryKeyId"),
            ("registry_public_key", "registryPublicKey"),
            ("commission_rate_basis_points", "commissionRateBasisPoints"),
            ("currency_count", "currencyCount"),
        ],
        store,
    );
    Ok(b)
}

pub(super) fn duplicate(e: &mongodb::error::Error) -> bool {
    use mongodb::error::{ErrorKind, WriteFailure};
    match e.kind.as_ref() {
        ErrorKind::Write(WriteFailure::WriteError(e)) => e.code == 11000,
        ErrorKind::Command(e) => e.code == 11000,
        _ => false,
    }
}

pub(super) async fn ensure_indexes(db: &Database) -> mongodb::error::Result<()> {
    for (collection, prefix) in [
        (mau::COLLECTION, "qmau_outbox_"),
        (revenue::COLLECTION, "revenue_outbox_"),
    ] {
        let index = |keys, name: &str, unique| {
            IndexModel::builder()
                .keys(keys)
                .options(
                    IndexOptions::builder()
                        .name(format!("{prefix}{name}"))
                        .unique(unique)
                        .build(),
                )
                .build()
        };
        db.collection::<Document>(collection)
            .create_indexes([
                index(
                    doc! {"deploymentId":1,"period":1,"revision":1},
                    "deployment_period_revision",
                    true,
                ),
                index(
                    doc! {"deploymentId":1,"status":1,"nextRetryAt":1,"period":1,"revision":1},
                    "delivery",
                    false,
                ),
                index(doc! {"idempotencyKey":1}, "idempotency", true),
            ])
            .await?;
    }
    let index = |keys, name: &str, unique| {
        IndexModel::builder()
            .keys(keys)
            .options(
                IndexOptions::builder()
                    .name(name.to_owned())
                    .unique(unique)
                    .build(),
            )
            .build()
    };
    db.collection::<Document>(super::operator_global_identity::COLLECTION)
        .create_indexes([
            index(
                doc! {"deploymentId":1,"localUserId":1},
                "global_identity_link_deployment_user",
                true,
            ),
            index(
                doc! {"deploymentId":1,"status":1,"keyVersion":1,"localUserId":1},
                "global_identity_link_presence",
                false,
            ),
        ])
        .await?;
    db.collection::<Document>(super::operator_global_identity_presence_report::COLLECTION).create_indexes([
 index(doc!{"deploymentId":1,"period":1,"revision":1,"chunkIndex":1},"global_identity_presence_deployment_period_revision_chunk",true),
 index(doc!{"deploymentId":1,"status":1,"nextRetryAt":1,"period":1,"revision":1,"chunkIndex":1},"global_identity_presence_delivery",false),
 index(doc!{"idempotencyKey":1},"global_identity_presence_idempotency",true),
 ]).await?;
    Ok(())
}

pub(super) fn long(d: &Document, key: &str) -> i64 {
    match d.get(key) {
        Some(Bson::Int32(v)) => i64::from(*v),
        Some(Bson::Int64(v)) => *v,
        _ => -1,
    }
}

pub(super) fn valid_report(n: &Network, item: &Document) -> bool {
    let revision = long(item, "revision");
    let prev = text(item, "supersedesBatchId");
    long(item, "schemaVersion") == 1
        && text(item, "deploymentId") == n.deployment_id()
        && text(item, "registryScope") == n.scope()
        && !text(item, "idempotencyKey").is_empty()
        && matches!(text(item, "status"), "ACCEPTED" | "PENDING" | "BLOCKED")
        && ((revision == 1 && prev.is_empty())
            || (revision > 1
                && prev.strip_prefix("batch_").is_some_and(|s| {
                    s.len() == 32
                        && s.bytes()
                            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
                })))
}

pub(super) async fn save_report(
    db: &Database,
    coll: &str,
    item: &mut Document,
) -> Result<(), Error> {
    let version = long(item, "version");
    if version < 0 {
        return Err("report version".into());
    }
    let filter = doc! {"_id":item.get_object_id("_id")?,"deploymentId":item.get_str("deploymentId")?,"version":version};
    item.insert("version", version.checked_add(1).ok_or("report version")?);
    match db
        .collection::<Document>(coll)
        .replace_one(filter, &*item)
        .await
    {
        Ok(r) if r.matched_count == 1 => {}
        result => {
            item.insert("version", version);
            result?;
            return Err("report conflict".into());
        }
    }
    Ok(())
}

fn report_dto(kind: ReportKind, item: &Document) -> Value {
    let mut response = json!({"id":item.get_object_id("_id").ok().map(|id|id.to_hex())});
    for k in [
        "period",
        "revision",
        "rulesetVersion",
        "status",
        "attemptCount",
        "nextRetryAt",
        "acceptedAt",
        "createdAt",
        "updatedAt",
    ] {
        response[k] = json!(item.get(k));
    }
    let fail = item.get_document("lastFailure").ok();
    response["failureCode"] = json!(fail.and_then(|f| f.get("code")));
    response["failureMessage"] = json!(fail.and_then(|f| f.get("message")));
    let batch_key = if kind == ReportKind::Revenue {
        response["failureRetryable"] = json!(fail.and_then(|f| f.get("retryable")));
        response["failedAt"] = json!(fail.and_then(|f| f.get("at")));
        response["supersedesBatchId"] = json!(text(item, "supersedesBatchId"));
        response["commissionRateBasisPoints"] = json!(item.get("commissionRateBasisPoints"));
        response["payloadHash"] = json!(item.get("payloadHash"));
        response["currencies"] = revenue::currency_dtos(item);
        "acceptedBatchId"
    } else {
        for k in [
            "windowStart",
            "windowEnd",
            "qualifiedMauCount",
            "actionCount",
        ] {
            response[k] = json!(item.get(k));
        }
        "batchId"
    };
    response[batch_key] = json!(
        item.get_document("acceptedResponse")
            .ok()
            .and_then(|b| b.get("batchId"))
    );
    response
}

#[derive(Default, serde::Deserialize)]
#[serde(default)]
pub struct ReportQuery {
    status: String,
    page: Option<i32>,
    size: Option<i32>,
}

#[derive(Default)]
pub(super) struct Totals {
    pub materialized: usize,
    pub submitted: usize,
    pub accepted: usize,
    pub pending: u64,
    pub blocked: u64,
}

pub(super) fn not_ready(code: &str) -> &'static str {
    match code {
        "REGISTRY_EVIDENCE_INVALID" => "BLOCKED",
        "REGISTRY_READ_FAILED" => "ERROR",
        _ => "DORMANT",
    }
}

pub(super) fn retry_delay(n: &Network, attempt: i64) -> Duration {
    let base = n.retry_delay();
    let base = if base.is_zero() {
        std::time::Duration::from_secs(60)
    } else {
        base
    };
    let delay = base.saturating_mul(1 << (attempt - 1).clamp(0, 10));
    Duration::try_from(delay)
        .unwrap_or(Duration::DAY)
        .min(Duration::DAY)
}
pub(super) fn retryable(status: u16) -> bool {
    matches!(status, 0 | 408 | 425 | 429 | 500..)
}

const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;
const CONFLICT: StatusCode = StatusCode::CONFLICT;
const BAD: StatusCode = StatusCode::BAD_REQUEST;

impl OperatorRegistry<'_> {
    pub async fn reports(&self, kind: ReportKind, q: ReportQuery) -> Result<Value, StatusCode> {
        let n = self.reporting().await.map_err(|code| {
            if kind == ReportKind::Revenue && not_ready(code) == "BLOCKED" {
                STORAGE
            } else {
                CONFLICT
            }
        })?;
        let (page, size) = (
            i64::from(q.page.unwrap_or(0)),
            i64::from(q.size.unwrap_or(25)),
        );
        if page < 0 || kind == ReportKind::Revenue && page > 1000000 || !(1..=100).contains(&size) {
            return Err(BAD);
        }
        let mut filter = doc! {"deploymentId":n.deployment_id()};
        match q.status.trim().to_ascii_uppercase().as_str() {
            "" => {}
            s @ ("PENDING" | "ACCEPTED" | "BLOCKED") => {
                filter.insert("status", s);
            }
            _ => return Err(BAD),
        }
        let c = self.db.collection::<Document>(kind.collection());
        let total = c
            .count_documents(filter.clone())
            .await
            .map_err(|_| STORAGE)? as i64;
        let offset = page * size;
        let mut items = Vec::new();
        if offset < total {
            let mut pipeline = vec![
                doc! {"$match":filter},
                doc! {"$sort":{"period":-1,"revision":-1}},
                doc! {"$limit":offset+size},
            ];
            if offset > 0 {
                pipeline.extend([doc!{"$group":{"_id":null,"items":{"$lastN":{"input":"$$ROOT","n":size.min(total-offset)}}}},doc!{"$unwind":"$items"},doc!{"$replaceWith":"$items"}]);
            }
            let mut rows = c.aggregate(pipeline).await.map_err(|_| STORAGE)?;
            while let Some(row) = rows.try_next().await.map_err(|_| STORAGE)? {
                items.push(report_dto(kind, &row));
            }
        }
        Ok(
            json!({"items":items,"page":page,"size":size,"totalElements":total,"totalPages":(total+size-1)/size}),
        )
    }
    pub async fn requeue(&self, kind: ReportKind, raw: &str) -> Result<Value, StatusCode> {
        let n = self.reporting().await.map_err(|code| {
            if kind == ReportKind::Revenue && not_ready(code) == "BLOCKED" {
                STORAGE
            } else {
                CONFLICT
            }
        })?;
        let id = ObjectId::parse_str(raw.trim()).map_err(|_| BAD)?;
        if id.to_hex() != raw.trim() {
            return Err(BAD);
        }
        let mut item = self
            .db
            .collection::<Document>(kind.collection())
            .find_one(doc! {"_id":id,"deploymentId":n.deployment_id()})
            .await
            .map_err(|_| STORAGE)?
            .ok_or(StatusCode::NOT_FOUND)?;
        if text(&item, "status") != "BLOCKED" {
            return Err(CONFLICT);
        }
        match kind {
            ReportKind::Measurement => {
                mau::validated(&n, &item).map_err(|_| CONFLICT)?;
            }
            ReportKind::Revenue => {
                revenue::validated(&n, &item).map_err(|_| CONFLICT)?;
            }
        }
        item.insert("status", "PENDING");
        item.remove("nextRetryAt");
        item.insert("updatedAt", iso(OffsetDateTime::now_utc()));
        save_report(self.db, kind.collection(), &mut item)
            .await
            .map_err(|_| CONFLICT)?;
        Ok(report_dto(kind, &item))
    }

    pub(super) fn sync_status(&self, state: &str, code: &str, t: Totals) -> Value {
        let key = if code == "MEASUREMENT_SYNCHRONIZATION_FAILED" {
            "operator.measurements.error.synchronize".to_owned()
        } else {
            format!("operator.reporting.{}", code.to_ascii_lowercase())
        };
        json!({"state":state,"code":code,"message":self.labels.snapshot().request_message(self.accept,&key),
 "materialized":t.materialized,"submitted":t.submitted,"accepted":t.accepted,"pending":t.pending,"blocked":t.blocked,"synchronizedAt":iso(OffsetDateTime::now_utc())})
    }

    pub async fn synchronize_measurements(&self, force: bool) -> Value {
        static MEASURING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
        let Ok(_lock) = MEASURING.try_lock() else {
            return self.sync_status("BUSY", "SYNCHRONIZATION_RUNNING", Totals::default());
        };
        let n = match self.reporting().await {
            Ok(n) => n,
            Err(code) => return self.sync_status(not_ready(code), code, Totals::default()),
        };
        self.measurements(&n, force).await.unwrap_or_else(|_| {
            self.sync_status(
                "ERROR",
                "MEASUREMENT_SYNCHRONIZATION_FAILED",
                Totals::default(),
            )
        })
    }

    async fn measurements(&self, n: &Network, force: bool) -> Result<Value, Error> {
        let mut t = Totals::default();
        let mut failed = false;
        for _ in 0..2 {
            t.materialized += self
                .materialize_measurements(n, OffsetDateTime::now_utc())
                .await?;
            let previous = t.accepted;
            for mut item in self.pending_reports(n, mau::COLLECTION, force, 16).await? {
                t.submitted += 1;
                match self.deliver_measurement(n, &mut item).await {
                    Ok(()) => t.accepted += 1,
                    Err(e) => {
                        failed = true;
                        self.measurement_failure(n, &item, e).await?;
                    }
                }
            }
            if t.accepted == previous {
                break;
            }
        }
        self.count_reports(n, mau::COLLECTION, &mut t).await?;
        let (state, code) = if t.blocked > 0 {
            ("BLOCKED", "MEASUREMENT_REPORT_BLOCKED")
        } else if failed {
            ("ERROR", "MEASUREMENT_DELIVERY_RETRY_SCHEDULED")
        } else {
            ("READY", "SYNCHRONIZED")
        };
        Ok(self.sync_status(state, code, t))
    }

    pub(super) async fn pending_reports(
        &self,
        n: &Network,
        coll: &str,
        force: bool,
        limit: usize,
    ) -> Result<Vec<Document>, Error> {
        let mut rows = self
            .db
            .collection::<Document>(coll)
            .find(doc! {"deploymentId":n.deployment_id(),"status":"PENDING"})
            .sort(doc! {"period":1,"revision":1})
            .batch_size(limit.min(100) as u32)
            .await?;
        let now = OffsetDateTime::now_utc();
        let mut candidates = Vec::new();
        while let Some(row) = rows.try_next().await? {
            if !force && parse_exact_instant(text(&row, "nextRetryAt")).is_some_and(|at| at > now) {
                continue;
            }
            candidates.push(row);
            if candidates.len() >= limit {
                break;
            }
        }
        Ok(candidates)
    }

    pub(super) async fn count_reports(
        &self,
        n: &Network,
        coll: &str,
        t: &mut Totals,
    ) -> Result<(), Error> {
        let c = self.db.collection::<Document>(coll);
        t.pending = c
            .count_documents(doc! {"deploymentId":n.deployment_id(),"status":"PENDING"})
            .await?;
        t.blocked = c
            .count_documents(doc! {"deploymentId":n.deployment_id(),"status":"BLOCKED"})
            .await?;
        Ok(())
    }

    async fn measurement_failure(
        &self,
        n: &Network,
        item: &Document,
        error: Error,
    ) -> Result<(), Error> {
        let mut stored = self
            .db
            .collection::<Document>(mau::COLLECTION)
            .find_one(doc! {"_id":item.get_object_id("_id")?,"deploymentId":n.deployment_id()})
            .await?
            .ok_or("missing report")?;
        if text(&stored, "status") != "PENDING" || long(&stored, "version") != long(item, "version")
        {
            return Ok(());
        }
        let (retry, code) = if let Some(e) = error.downcast_ref::<HTTPError>() {
            (
                retryable(e.status),
                if e.code.is_empty() {
                    "MEASUREMENT_REJECTED"
                } else {
                    &e.code
                },
            )
        } else if error.is::<mongodb::error::Error>() {
            (true, "MEASUREMENT_PERSISTENCE_RETRY")
        } else {
            (false, "INVALID_QMAU_RECEIPT")
        };
        self.record_failure(n, mau::COLLECTION, &mut stored, code, retry)
            .await
    }
    pub(super) async fn record_failure(
        &self,
        n: &Network,
        coll: &str,
        stored: &mut Document,
        code: &str,
        retry: bool,
    ) -> Result<(), Error> {
        let label = if retry {
            "operator.reporting.retry"
        } else {
            "operator.reporting.rejected"
        };
        let now = OffsetDateTime::now_utc();
        stored.insert("lastFailure",doc!{"code":code,"message":self.labels.snapshot().message("en",label),"at":iso(now),"retryable":retry});
        stored.insert("updatedAt", iso(now));
        if retry {
            stored.insert(
                "nextRetryAt",
                iso(now + retry_delay(n, long(&stored, "attemptCount"))),
            );
        } else {
            stored.insert("status", "BLOCKED");
            stored.remove("nextRetryAt");
        }
        save_report(self.db, coll, stored).await
    }
}

pub fn start(db: Database, labels: myscoutee_base::domain::localization::Cache) {
    schedule(
        db.clone(),
        labels.clone(),
        ReportKind::Measurement,
        "MEASUREMENT",
        90000,
    );
    schedule(db, labels, ReportKind::Revenue, "REVENUE", 60000);
}
pub(super) fn delays(
    topic: &str,
    initial_ms: u64,
    interval_ms: u64,
) -> (std::time::Duration, std::time::Duration) {
    let delay = |name: &str, fallback: u64| {
        std::time::Duration::from_millis(
            std::env::var(format!("OPERATOR_{topic}_{name}_MS"))
                .ok()
                .and_then(|v| v.parse().ok())
                .filter(|v| name != "DELAY" || *v > 0)
                .unwrap_or(fallback),
        )
    };
    (
        delay("INITIAL_DELAY", initial_ms),
        delay("DELAY", interval_ms),
    )
}
fn schedule(
    db: Database,
    labels: myscoutee_base::domain::localization::Cache,
    kind: ReportKind,
    topic: &'static str,
    initial_ms: u64,
) {
    let (initial, interval) = delays(&format!("{topic}_REPORTER"), initial_ms, 3600000);
    tokio::spawn(async move {
        let config = crate::domain::registry::Registry::load(false);
        let s = OperatorRegistry {
            db: &db,
            config: &config,
            actor: "",
            labels: &labels.messages("en").await,
            accept: "en",
        };
        tokio::time::sleep(initial).await;
        loop {
            let status = match kind {
                ReportKind::Measurement => s.synchronize_measurements(false).await,
                ReportKind::Revenue => s.synchronize_revenue(false).await,
            };
            if matches!(status["state"].as_str(), Some("BLOCKED" | "ERROR")) {
                eprintln!("{topic} {}: {}", status["state"], status["code"]);
            }
            tokio::time::sleep(interval).await;
        }
    });
}
