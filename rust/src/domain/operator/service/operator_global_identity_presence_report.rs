use super::{
    operator_global_identity as links,
    operator_qualified_mau_calculator::calculate,
    operator_qualified_mau_report as mau,
    operator_registry::OperatorRegistry,
    operator_report_delivery::{long, retryable, save_report},
};
use crate::domain::registry::{
    HTTPError, Network,
    global_identity_voprf_client::{IdentityKey, SUITE},
    registry_global_identity::{valid_id, valid_token},
    registry_global_identity_presence::{GlobalIdentityPresenceBatchResponse, PresenceChunk},
};
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{self, Document, doc, oid::ObjectId},
};
use myscoutee_base::{
    common::{
        bootstrap::Error,
        iso, parse_exact_instant,
        security::crypto::signatures::{canonical, sha256, utc_timestamp, valid_hash},
    },
    domain::chat::mapper::chat::text,
};
use ring::digest::{Context, SHA256};
use std::collections::{BTreeMap, HashSet};
use time::{Duration, OffsetDateTime};
pub(super) const COLLECTION: &str = "globalIdentityPresenceChunkOutbox";
const SIZE: usize = 512;
const MAX_CHUNKS: usize = 4096;
const MAX_ATTEMPTS: usize = 4096;
const MISMATCH: &str = "GLOBAL_IDENTITY_QMAU_EVIDENCE_MISMATCH";
const CAPACITY: &str = "GLOBAL_IDENTITY_PRESENCE_CAPACITY_EXCEEDED";
const SUPERSEDED: &str = "GLOBAL_IDENTITY_SUPERSEDED_BEFORE_PRESENCE";

fn set_hash(ids: &[impl AsRef<str>]) -> String {
    let mut h = Context::new(&SHA256);
    h.update(
        format!(
            "myscoutee-registry-global-identity-presence-set-v1\n{}\n",
            ids.len()
        )
        .as_bytes(),
    );
    for id in ids {
        h.update(id.as_ref().as_bytes());
        h.update(b"\n");
    }
    format!(
        "sha256:{}",
        super::operator_qualified_mau_calculator::finish_hex(h)
    )
}
fn request(d: &Document) -> Result<PresenceChunk<'_>, Error> {
    Ok(PresenceChunk {
        deployment_id: d.get_str("deploymentId")?,
        submission_id: d.get_str("submissionId")?,
        period: d.get_str("period")?,
        revision: long(d, "revision"),
        supersedes_batch_id: text(d, "supersedesBatchId"),
        reported_qmau_count: long(d, "reportedQmauCount"),
        key_version: long(d, "keyVersion"),
        suite: d.get_str("suite")?,
        chunk_index: long(d, "chunkIndex"),
        chunk_count: long(d, "chunkCount"),
        total_commitment_count: long(d, "totalCommitmentCount"),
        commitment_set_hash: d.get_str("commitmentSetHash")?,
        network_identity_commitments: d
            .get_array("networkIdentityCommitments")?
            .iter()
            .map(|v| v.as_str().ok_or("identity hash"))
            .collect::<Result<Vec<_>, _>>()?,
        idempotency_key: d.get_str("idempotencyKey")?,
        payload_hash: text(d, "payloadHash"),
    })
}
fn hashes(d: &Document, q: &PresenceChunk<'_>, scope: &str) -> Result<Vec<String>, Error> {
    let mut out = Vec::new();
    if d.contains_key("signedRequestHashes") {
        let hashes = d.get_array("signedRequestHashes")?;
        if hashes.len() > MAX_ATTEMPTS {
            return Err("presence history length".into());
        }
        let mut seen = HashSet::with_capacity(hashes.len());
        for value in hashes {
            let h = value.as_str().ok_or("request hash")?;
            if !valid_hash(h) || !seen.insert(h) {
                return Err("presence history".into());
            }
            out.push(h.to_owned());
        }
    }
    let attempts = long(d, "attemptCount");
    if attempts < 0 || (attempts > 0) != d.contains_key("lastAttempt") {
        return Err("presence attempts".into());
    }
    if attempts > 0 {
        let a = d.get_document("lastAttempt")?;
        let ts = a.get_str("timestamp")?;
        let nonce = a.get_str("nonce")?;
        utc_timestamp(ts)?;
        if !valid_token(nonce) || text(a, "signature").is_empty() {
            return Err("attempt signature".into());
        }
        let hash = q.request_hash(scope, ts, nonce)?;
        if !out.contains(&hash) {
            out.push(hash);
        }
    }
    if out.len() > MAX_ATTEMPTS || out.len() as i64 > attempts {
        return Err("presence history count".into());
    }
    Ok(out)
}

fn validate<'a>(n: &Network, d: &'a Document, src: &Document) -> Result<PresenceChunk<'a>, Error> {
    let q = request(d)?;
    let size = q.network_identity_commitments.len();
    let materialized = d.get_bool("materializationComplete") != Ok(false);
    if long(d, "schemaVersion") != 2
        || d.get_str("qmauReportId")? != src.get_object_id("_id")?.to_hex()
        || d.get_str("qmauCommitmentHash")? != src.get_str("commitmentHash")?
        || q.period != src.get_str("period")?
        || q.revision != long(src, "revision")
        || q.reported_qmau_count != long(src, "qualifiedMauCount")
        || d.get_str("registryScope")? != n.scope()
        || q.deployment_id != n.deployment_id()
        || q.suite != SUITE
        || q.key_version <= 0
        || !valid_id(q.submission_id, "gipsub_")
        || q.chunk_index < 0
        || q.chunk_count <= q.chunk_index
        || q.chunk_count > MAX_CHUNKS as i64
        || q.total_commitment_count < size as i64
        || q.total_commitment_count > q.reported_qmau_count
        || size > 4096
        || materialized && size > SIZE
        || !valid_hash(q.commitment_set_hash)
        || !valid_token(q.idempotency_key)
        || !q.supersedes_batch_id.is_empty() && !valid_id(q.supersedes_batch_id, "batch_")
        || !q.network_identity_commitments.is_sorted()
        || q.network_identity_commitments
            .iter()
            .any(|v| !valid_hash(v))
        || q.hash()? != q.payload_hash
    {
        return Err("invalid presence chunk".into());
    }
    let history = hashes(d, &q, n.scope())?;
    let status = d.get_str("status")?;
    if !materialized {
        let failure = d.get_document("lastFailure")?;
        if status != "BLOCKED"
            || long(d, "attemptCount") != 0
            || d.contains_key("nextRetryAt")
            || failure.get_bool("retryable")?
            || !matches!(failure.get_str("code")?, MISMATCH | SUPERSEDED | CAPACITY)
        {
            return Err("blocked materialization".into());
        }
    }
    match status {
        "ACCEPTED" => {
            let r: GlobalIdentityPresenceBatchResponse =
                bson::from_document(d.get_document("acceptedResponse")?.clone())?;
            if d.get_str("acceptedAt")? != r.accepted_at {
                return Err("presence timestamp".into());
            }
            n.verify_presence(&q, &history, &r)?;
        }
        "PENDING" | "BLOCKED"
            if !d.contains_key("acceptedAt") && !d.contains_key("acceptedResponse") => {}
        _ => return Err("presence status".into()),
    }
    Ok(q)
}

struct Revision {
    rows: Vec<Document>,
    ready: bool,
    started: bool,
    skippable: bool,
    batch: Option<String>,
}
fn inspect(n: &Network, rows: Vec<Document>, src: &Document) -> Result<Revision, Error> {
    let head = rows.first().ok_or("missing presence chunks")?;
    let mut structural = long(head, "chunkCount") == rows.len() as i64;
    let (mut materialized, mut accepted, mut skippable, mut started) = (true, true, true, false);
    let mut ids = Vec::new();
    let mut batch = None;
    for (i, d) in rows.iter().enumerate() {
        let q = validate(n, d, src)?;
        if q.chunk_index != i as i64
            || q.submission_id != head.get_str("submissionId")?
            || q.key_version != long(head, "keyVersion")
            || q.commitment_set_hash != head.get_str("commitmentSetHash")?
            || q.chunk_count != long(head, "chunkCount")
            || q.total_commitment_count != long(head, "totalCommitmentCount")
            || q.supersedes_batch_id != text(head, "supersedesBatchId")
        {
            structural = false;
        }
        materialized &= d.get_bool("materializationComplete") != Ok(false);
        started |= long(d, "attemptCount") > 0;
        if d.get_document("lastFailure")
            .is_ok_and(|f| text(f, "code") == SUPERSEDED)
        {
            skippable = false;
        }
        if d.get_str("status")? != "ACCEPTED" {
            accepted = false;
        } else if !accepted {
            return Err("presence order".into());
        }
        ids.extend(q.network_identity_commitments);
        if let Ok(b) = d.get_document("acceptedResponse")
            && b.get_bool("complete")?
        {
            if !accepted || !structural || !materialized || i + 1 != rows.len() {
                return Err("presence final receipt order".into());
            }
            batch = Some(b.get_str("batchId")?.to_owned());
        }
    }
    let ready = structural && materialized;
    if ready
        && (ids.len() as i64 != long(head, "totalCommitmentCount")
            || !ids.is_sorted()
            || set_hash(&ids) != head.get_str("commitmentSetHash")?)
    {
        return Err("presence manifest".into());
    }
    Ok(Revision {
        rows,
        ready,
        started,
        skippable: !materialized && !started && skippable,
        batch,
    })
}

async fn commitments(
    db: &Database,
    n: &Network,
    key: &IdentityKey,
    month: &str,
    users: &[String],
) -> Result<Vec<String>, Error> {
    links::prepare_identity_links(db, n, key, month, users).await?;
    let mut ids = Vec::with_capacity(users.len());
    for part in users.chunks(512) {
        let query = doc! {"deploymentId":n.deployment_id(),"localUserId":{"$in":part.to_vec()},"status":"ACTIVE","keyVersion":key.key_version,"suite":SUITE,"activeFromPeriod":{"$lte":month},"$or":[{"inactiveFromPeriod":null},{"inactiveFromPeriod":""},{"inactiveFromPeriod":{"$gt":month}}]};
        let mut cur = db
            .collection::<Document>(links::COLLECTION)
            .find(query)
            .projection(doc! {"networkIdentityCommitment":1,"_id":0})
            .await?;
        while let Some(d) = cur.try_next().await? {
            let id = d.get_str("networkIdentityCommitment")?;
            if !valid_hash(id) {
                return Err("invalid identity commitment".into());
            }
            ids.push(id.to_owned());
        }
    }
    if ids.len() != users.len() {
        return Err("missing qualified identities".into());
    }
    ids.sort_unstable();
    Ok(ids)
}
fn block(d: &mut Document, code: &str, stamp: &str) {
    d.insert("materializationComplete", false);
    d.insert("status", "BLOCKED");
    d.insert(
        "lastFailure",
        doc! {"code":code,"at":stamp,"retryable":false},
    );
    d.insert("updatedAt", stamp);
    d.remove("nextRetryAt");
}

async fn materialize(
    db: &Database,
    n: &Network,
    key: &IdentityKey,
    src: &Document,
    previous: &str,
    old: Option<Revision>,
) -> Result<Revision, Error> {
    let month = src.get_str("period")?;
    let snapshot = calculate(db, month, true).await?;
    let rev = long(src, "revision");
    let evidence = src.get_str("commitmentHash")?;
    let count = long(src, "qualifiedMauCount");
    let (ids, failure) =
        if snapshot.commitment_hash != evidence || snapshot.qualified_mau_count != count {
            (Vec::new(), MISMATCH)
        } else if snapshot.qualified_user_ids.len() > SIZE * MAX_CHUNKS {
            (Vec::new(), CAPACITY)
        } else {
            (
                commitments(db, n, key, month, &snapshot.qualified_user_ids).await?,
                "",
            )
        };
    let manifest = set_hash(&ids);
    let version = key.key_version.to_string();
    let revision = rev.to_string();
    let mut fields = vec![
        "presence-submission",
        n.scope(),
        n.deployment_id(),
        month,
        &revision,
        evidence,
        &version,
        SUITE,
    ];
    match failure {
        MISMATCH => {
            fields = vec![
                "presence-mismatch",
                n.deployment_id(),
                month,
                &revision,
                evidence,
            ]
        }
        CAPACITY => fields[0] = "presence-capacity-exceeded",
        _ => fields.push(&manifest),
    }
    let hash = sha256(&canonical(false, &fields)?);
    let submission = format!("gipsub_{}", &hash[7..39]);
    let pieces = ids.len().div_ceil(SIZE).max(1);
    let mut existing = BTreeMap::new();
    if let Some(old) = old {
        if old.started {
            return Err("attempted presence revision".into());
        }
        for row in old.rows {
            existing.insert(long(&row, "chunkIndex"), row);
        }
    }
    let mut rows = Vec::with_capacity(pieces);
    let stamp = iso(OffsetDateTime::now_utc());
    let source = src.get_object_id("_id")?.to_hex();
    let mut iter = ids.into_iter();
    let total = iter.len() as i64;
    for i in 0..pieces {
        let stable = sha256(&canonical(
            false,
            &[
                "presence-chunk",
                n.scope(),
                n.deployment_id(),
                &submission,
                &i.to_string(),
            ],
        )?);
        let chunk: Vec<String> = iter.by_ref().take(SIZE).collect();
        let mut d = doc! {"_id":ObjectId::parse_str(&stable[7..31])?,"schemaVersion":2,"registryScope":n.scope(),"deploymentId":n.deployment_id(),"qmauReportId":&source,"qmauCommitmentHash":evidence,"period":month,"revision":rev,"reportedQmauCount":count,"keyVersion":key.key_version,"suite":SUITE,"submissionId":&submission,"chunkIndex":i as i32,"chunkCount":pieces as i32,"totalCommitmentCount":total,"commitmentSetHash":&manifest,"networkIdentityCommitments":chunk,"materializationComplete":true,"idempotencyKey":format!("gipresencechunk_{}",&stable[7..55]),"status":"PENDING","attemptCount":0,"signedRequestHashes":[],"createdAt":&stamp,"updatedAt":&stamp};
        if !previous.is_empty() {
            d.insert("supersedesBatchId", previous);
        }
        let hash = request(&d)?.hash()?;
        d.insert("payloadHash", &hash);
        if !failure.is_empty() {
            block(&mut d, failure, &stamp);
        }
        if let Some(saved) = existing.remove(&(i as i64)) {
            d.insert("_id", saved.get_object_id("_id")?);
            d.insert("version", long(&saved, "version"));
            d.insert("createdAt", saved.get_str("createdAt")?);
            if text(&saved, "payloadHash") == hash
                && saved
                    .get_document("lastFailure")
                    .map(|f| text(f, "code"))
                    .unwrap_or_default()
                    == failure
                && saved.get("materializationComplete") == d.get("materializationComplete")
            {
                d = saved;
            } else {
                save_report(db, COLLECTION, &mut d).await?;
            }
        } else {
            d.insert("version", 0i64);
            db.collection::<Document>(COLLECTION).insert_one(&d).await?;
        }
        rows.push(d);
    }
    for d in existing.into_values() {
        let query = doc! {"_id":d.get_object_id("_id")?,"deploymentId":n.deployment_id(),"version":long(&d,"version"),"attemptCount":0,"status":{"$ne":"ACCEPTED"}};
        if db
            .collection::<Document>(COLLECTION)
            .delete_one(query)
            .await?
            .deleted_count
            != 1
        {
            return Err("concurrent presence change".into());
        }
    }
    inspect(n, rows, src)
}

async fn deliver(db: &Database, n: &Network, d: &mut Document) -> Result<(), Error> {
    let q = request(d)?;
    let mut history = hashes(d, &q, n.scope())?;
    if history.len() >= MAX_ATTEMPTS {
        return Err("presence history full".into());
    }
    let body = n.sign_presence(&q)?;
    let ts = body["timestamp"].as_str().ok_or("timestamp")?;
    let nonce = body["nonce"].as_str().ok_or("nonce")?;
    history.push(q.request_hash(n.scope(), ts, nonce)?);
    d.insert("signedRequestHashes", history.clone());
    d.insert("lastAttempt",doc!{"timestamp":ts,"nonce":nonce,"signature":body["signature"].as_str().ok_or("signature")?});
    d.insert("attemptCount", long(d, "attemptCount") as i32 + 1);
    d.insert("updatedAt", ts);
    save_report(db, COLLECTION, d).await?;
    let response = n.submit_presence(&body).await?;
    n.verify_presence(&request(d)?, &history, &response)?;
    let mut receipt = bson::to_document(&response)?;
    for key in ["chunkIndex", "chunkCount", "receivedChunkCount"] {
        receipt.insert(key, long(&receipt, key) as i32);
    }
    d.insert("acceptedResponse", receipt);
    d.insert("acceptedAt", response.accepted_at);
    d.insert("status", "ACCEPTED");
    d.insert("updatedAt", iso(OffsetDateTime::now_utc()));
    d.remove("lastFailure");
    d.remove("nextRetryAt");
    save_report(db, COLLECTION, d).await
}
async fn record_failure(
    db: &Database,
    n: &Network,
    item: &Document,
    reason: Error,
) -> Result<(), Error> {
    let mut d = db
        .collection::<Document>(COLLECTION)
        .find_one(doc! {"_id":item.get_object_id("_id")?,"deploymentId":n.deployment_id()})
        .await?
        .ok_or("missing chunk")?;
    if text(&d, "status") != "PENDING" || long(&d, "version") != long(item, "version") {
        return Ok(());
    }
    let (retry, code) = if let Some(http) = reason.downcast_ref::<HTTPError>() {
        (
            retryable(http.status),
            if http.code.is_empty() {
                "GLOBAL_IDENTITY_PRESENCE_REJECTED"
            } else {
                &http.code
            },
        )
    } else if reason.is::<mongodb::error::Error>() {
        (true, "GLOBAL_IDENTITY_PRESENCE_PERSISTENCE_RETRY")
    } else {
        (false, "INVALID_GLOBAL_IDENTITY_PRESENCE_RECEIPT")
    };
    let now = OffsetDateTime::now_utc();
    d.insert("updatedAt", iso(now));
    d.insert(
        "lastFailure",
        doc! {"at":iso(now),"code":code,"retryable":retry},
    );
    if retry {
        let minutes = (1i64 << (long(&d, "attemptCount") - 1).clamp(0, 11)).min(1440);
        d.insert("nextRetryAt", iso(now + Duration::minutes(minutes)));
    } else {
        d.insert("status", "BLOCKED");
        d.remove("nextRetryAt");
    }
    save_report(db, COLLECTION, &mut d).await
}

impl OperatorRegistry<'_> {
    pub(super) async fn synchronize_presence(&self, n: &Network, force: bool) -> Result<(), Error> {
        let key = n.current_identity_key().await?;
        let accepted: Vec<Document> = self
            .db
            .collection::<Document>(mau::COLLECTION)
            .find(doc! {"deploymentId":n.deployment_id(),"status":"ACCEPTED"})
            .sort(doc! {"period":1,"revision":1})
            .await?
            .try_collect()
            .await?;
        for src in &accepted {
            mau::validated(n, src)?;
        }
        let mut cursor = self
            .db
            .collection::<Document>(COLLECTION)
            .find(doc! {"deploymentId":n.deployment_id()})
            .sort(doc! {"period":1,"revision":1,"chunkIndex":1})
            .batch_size(64)
            .await?;
        let mut head = cursor.try_next().await?;
        let mut budget = 16;
        // Bound private data to one period and reuse the verified QMAU source for every chunk.
        for sources in accepted.chunk_by(|a, b| a.get("period") == b.get("period")) {
            let month = sources[0].get_str("period")?;
            let mut groups = BTreeMap::<i64, Vec<Document>>::new();
            while let Some(d) = head.as_ref() {
                let period = d.get_str("period")?;
                if period > month {
                    break;
                }
                if period != month {
                    return Err("missing presence source".into());
                }
                groups
                    .entry(long(d, "revision"))
                    .or_default()
                    .push(head.take().unwrap());
                head = cursor.try_next().await?;
            }
            let mut revisions = BTreeMap::new();
            let mut latest = None;
            let mut finalized = 0;
            for src in sources {
                let rev = long(src, "revision");
                if let Some(rows) = groups.remove(&rev) {
                    let v = inspect(n, rows, src)?;
                    if v.batch.is_some() {
                        finalized = rev;
                    }
                    revisions.insert(rev, v);
                    latest = Some(rev);
                }
            }
            if !groups.is_empty() {
                return Err("missing source revision".into());
            }
            for src in sources {
                let rev = long(src, "revision");
                let mut previous = String::new();
                if let Some(old) = revisions.get(&rev) {
                    if finalized > rev
                        || old.started
                        || old.ready && long(&old.rows[0], "keyVersion") == key.key_version
                    {
                        continue;
                    }
                    previous = text(&old.rows[0], "supersedesBatchId").to_owned();
                } else if let Some(latest) = latest {
                    let prior = revisions.get_mut(&latest).ok_or("previous revision")?;
                    if let Some(batch) = &prior.batch {
                        previous = batch.clone();
                    } else if finalized == 0 && prior.skippable {
                        let stamp = iso(OffsetDateTime::now_utc());
                        for d in &mut prior.rows {
                            block(d, SUPERSEDED, &stamp);
                            save_report(self.db, COLLECTION, d).await?;
                        }
                    } else {
                        continue;
                    }
                }
                let v =
                    materialize(self.db, n, &key, src, &previous, revisions.remove(&rev)).await?;
                revisions.insert(rev, v);
                latest = Some(rev);
            }
            for v in revisions.values_mut() {
                if !v.ready || v.batch.is_some() {
                    continue;
                }
                for d in &mut v.rows {
                    if budget == 0 {
                        break;
                    }
                    if text(d, "status") == "ACCEPTED" {
                        continue;
                    }
                    if text(d, "status") != "PENDING"
                        || !force
                            && parse_exact_instant(text(d, "nextRetryAt"))
                                .is_some_and(|t| t > OffsetDateTime::now_utc())
                    {
                        break;
                    }
                    if let Err(e) = deliver(self.db, n, d).await {
                        record_failure(self.db, n, d, e).await?;
                        break;
                    }
                    budget -= 1;
                }
            }
        }
        if head.is_some() {
            return Err("presence without source".into());
        }
        Ok(())
    }
}
