use super::{
    operator_qualified_mau_calculator::calculate,
    operator_registry::OperatorRegistry,
    operator_report_delivery::{long, receipt_fields, save_report, valid_report},
};
use crate::domain::registry::{
    BatchResponse, Network,
    registry_reporting::{KIND, MauBatch, RULESET, measurement_key},
};
use futures_util::TryStreamExt;
use mongodb::bson::{self, Document, doc, oid::ObjectId};
use myscoutee_base::{
    common::{bootstrap::Error, iso, security::crypto::signatures::utc_timestamp},
    domain::chat::mapper::chat::text,
};
use std::collections::HashMap;
use time::{Month, OffsetDateTime};

pub(super) const COLLECTION: &str = "qualifiedMauReportOutbox";

pub(super) fn validated<'a>(n: &Network, item: &'a Document) -> Result<MauBatch<'a>, Error> {
    let q = MauBatch {
        period: item.get_str("period")?,
        revision: long(item, "revision"),
        supersedes: text(item, "supersedesBatchId"),
        count: long(item, "qualifiedMauCount"),
        commitment: item.get_str("commitmentHash")?,
        idempotency_key: item.get_str("idempotencyKey")?,
    };
    let hash = item.get_str("payloadHash")?;
    if !valid_report(n, item)
        || item.get_str("kind")? != KIND
        || item.get_str("rulesetVersion")? != RULESET
        || q.payload_hash()? != hash
    {
        return Err("invalid measurement record".into());
    }
    utc_timestamp(item.get_str("windowStart")?)?;
    utc_timestamp(item.get_str("windowEnd")?)?;
    let counts = item.get_document("actionCounts")?;
    let mut total = 0_i64;
    for key in counts.keys() {
        let count = long(counts, key);
        if !matches!(
            key.as_str(),
            "rate" | "join" | "message" | "host" | "book" | "verified-attendance"
        ) || count <= 0
        {
            return Err("invalid action".into());
        }
        total = total.checked_add(count).ok_or("action count overflow")?;
    }
    if total != long(item, "actionCount") {
        return Err("incorrect action total".into());
    }
    if text(item, "status") == "ACCEPTED" {
        let stored = item.get_document("acceptedResponse")?.clone();
        let b: BatchResponse = bson::from_document(receipt_fields(stored, false)?)?;
        n.verify_mau(&q, hash, &b)?;
    }
    Ok(q)
}

impl OperatorRegistry<'_> {
    pub(super) async fn materialize_measurements(
        &self,
        n: &Network,
        now: OffsetDateTime,
    ) -> Result<usize, Error> {
        let collection = self.db.collection::<Document>(COLLECTION);
        let mut cursor = collection
            .find(doc! {"deploymentId":n.deployment_id()})
            .sort(doc! {"period":1,"revision":1})
            .await?;
        let mut latest = HashMap::new();
        while let Some(item) = cursor.try_next().await? {
            validated(n, &item)?;
            latest.insert(item.get_str("period")?.to_owned(), item);
        }
        let mut periods = vec![];
        let (mut year, mut month) = (now.year(), now.month());
        for _ in 0..6 {
            if month == Month::January {
                year -= 1;
            }
            month = month.previous();
            periods.push(format!("{year:04}-{:02}", month as u8));
        }
        let stamp = iso(now);
        let mut inserted = 0;
        for period in periods.into_iter().rev() {
            let previous = latest.get(&period);
            if previous.is_some_and(|p| text(p, "status") != "ACCEPTED") {
                continue;
            }
            let snapshot = calculate(self.db, &period, false).await?;
            let (revision, supersedes) = if let Some(row) = previous {
                if long(row, "qualifiedMauCount") == snapshot.qualified_mau_count
                    && long(row, "actionCount") == snapshot.action_count
                    && text(row, "commitmentHash") == snapshot.commitment_hash
                    && text(row, "windowStart") == snapshot.window_start
                    && text(row, "windowEnd") == snapshot.window_end
                {
                    continue;
                }
                (
                    long(row, "revision").checked_add(1).ok_or("revision")?,
                    row.get_document("acceptedResponse")?.get_str("batchId")?,
                )
            } else {
                (1, "")
            };
            let key = measurement_key()?;
            let batch = MauBatch {
                period: &period,
                revision,
                supersedes,
                count: snapshot.qualified_mau_count,
                commitment: &snapshot.commitment_hash,
                idempotency_key: &key,
            };
            let hash = batch.payload_hash()?;
            let mut item = doc! {"_id":ObjectId::new(),"version":0_i64,"schemaVersion":1,"registryScope":n.scope(),"deploymentId":n.deployment_id(),
            "period":period,"windowStart":snapshot.window_start,"windowEnd":snapshot.window_end,"revision":revision,"kind":KIND,"rulesetVersion":RULESET,
            "qualifiedMauCount":snapshot.qualified_mau_count,"actionCount":snapshot.action_count,"actionCounts":bson::to_document(&snapshot.action_counts)?,"commitmentHash":snapshot.commitment_hash,
            "payloadHash":hash,"idempotencyKey":key,"status":"PENDING","attemptCount":0,"createdAt":&stamp,"updatedAt":&stamp};
            if !supersedes.is_empty() {
                item.insert("supersedesBatchId", supersedes);
            }
            validated(n, &item)?;
            match collection.insert_one(item).await {
                Ok(_) => inserted += 1,
                Err(e) if super::operator_report_delivery::duplicate(&e) => continue,
                Err(e) => return Err(e.into()),
            }
        }
        Ok(inserted)
    }
    pub(super) async fn deliver_measurement(
        &self,
        n: &Network,
        item: &mut Document,
    ) -> Result<(), Error> {
        let request = n.sign_mau(&validated(n, item)?, item.get_str("payloadHash")?)?;
        let stamp = request["timestamp"].as_str().ok_or("timestamp")?;
        let attempt = doc! {"timestamp":stamp,"nonce":request["nonce"].as_str(),"signature":request["signature"].as_str(),"payloadHash":request["payload_hash"].as_str()};
        item.insert("lastAttempt", attempt);
        item.insert(
            "attemptCount",
            (long(item, "attemptCount").max(0) + 1) as i32,
        );
        item.insert("updatedAt", stamp);
        save_report(self.db, COLLECTION, item).await?;
        let b = n.submit_mau(&request).await?;
        n.verify_mau(&validated(n, item)?, item.get_str("payloadHash")?, &b)?;
        item.insert(
            "acceptedResponse",
            receipt_fields(bson::to_document(&b)?, true)?,
        );
        item.insert("acceptedAt", b.receipt.accepted_at);
        item.insert("status", "ACCEPTED");
        item.remove("nextRetryAt");
        item.remove("lastFailure");
        item.insert("updatedAt", iso(OffsetDateTime::now_utc()));
        save_report(self.db, COLLECTION, item).await
    }
}
