use super::{
    operator_registry::OperatorRegistry,
    operator_report_delivery::{long, save_report},
};
use crate::domain::registry::{
    Network, Registry,
    global_identity_voprf_client::{IdentityKey, SUITE, normalize_email},
    registry_global_identity::{
        GlobalIdentityMutationResponse, identity_token, period, valid_token,
    },
};
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{self, Document, doc, oid::ObjectId},
};
use myscoutee_base::{
    common::{
        bootstrap::Error,
        iso,
        security::crypto::signatures::{canonical, sha256, utc_timestamp, valid_hash},
    },
    domain::{accounts::Consents, chat::mapper::chat::text},
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use time::OffsetDateTime;

pub(super) const COLLECTION: &str = "globalIdentityLinkStates";
const CONSENT: &str = "global-dedup-consent-v1";
const DOMAIN: &str = "myscoutee-global-identity-consent-evidence-v1";

fn evidence_hash(e: &Document, nonce: &str) -> Result<String, Error> {
    let rev = long(e, "revisionVersion");
    if rev < 1 {
        return Err("consent revision".into());
    }
    Ok(sha256(&canonical(
        false,
        &[
            DOMAIN,
            e.get_str("revisionId")?,
            &rev.to_string(),
            e.get_str("acceptedAtIso")?,
            nonce,
        ],
    )?))
}

async fn validate_evidence(db: &Database, d: &mut Document, user: &str) -> Result<(), Error> {
    let nonce = d.get_str("consentEvidenceNonce")?;
    let expected = d.get_str("consentEvidenceCommitment")?;
    if d.contains_key("consentEvidence") {
        if evidence_hash(d.get_document("consentEvidence")?, nonce)? != expected {
            return Err("consent evidence".into());
        }
        return Ok(());
    }
    // Original protocol links and 1.5.2 operations interrupted before the first local receipt.
    if sha256(&canonical(
        false,
        &[
            DOMAIN,
            d.get_str("consentVersion")?,
            d.get_str("verifiedAt")?,
            nonce,
        ],
    )?) == expected
    {
        return Ok(());
    }
    let consent = Consents(db)
        .latest(user)
        .await?
        .ok_or("missing acceptance")?;
    let evidence = doc! {"revisionId":consent.revision_id,"revisionVersion":consent.revision_version,"acceptedAtIso":consent.accepted_at_iso};
    if evidence_hash(&evidence, nonce)? != expected {
        return Err("acceptance mismatch".into());
    }
    d.insert("consentEvidence", evidence);
    Ok(())
}

async fn validate_link(
    db: &Database,
    n: &Network,
    d: &mut Document,
    user: &str,
) -> Result<(), Error> {
    if long(d, "schemaVersion") != 1
        || d.get_str("registryScope")? != n.scope()
        || d.get_str("deploymentId")? != n.deployment_id()
        || user.is_empty()
        || d.get_str("localUserId")? != user
    {
        return Err("identity scope".into());
    }
    if d.get_bool("purgeRequested") == Ok(true) {
        utc_timestamp(d.get_str("purgeRequestedAt")?)?;
        if let Ok(at) = d.get_str("purgedAt") {
            utc_timestamp(at)?;
            if !user.starts_with("gitomb_")
                || d.contains_key("purgeTombstoneId")
                || !valid_token(d.get_str("purgeUnlinkIdempotencyKey")?)
            {
                return Err("invalid purge".into());
            }
        } else if !valid_token(d.get_str("purgeTombstoneId")?) {
            return Err("invalid tombstone".into());
        }
    }
    match d.get_str("status")? {
        "PENDING" if d.get_document("pendingOperation")?.get_str("action")? == "LINK" => {
            return Ok(());
        }
        "ACTIVE" | "UNLINKED" => {}
        _ => return Err("identity status".into()),
    }
    if !valid_token(d.get_str("linkId")?)
        || long(d, "keyVersion") < 1
        || d.get_str("suite")? != SUITE
        || d.get_str("consentVersion")? != CONSENT
        || !valid_hash(d.get_str("networkIdentityCommitment")?)
        || !period(d.get_str("activeFromPeriod")?)
        || d.get_str("inactiveFromPeriod")
            .is_ok_and(|v| !v.is_empty() && !period(v))
    {
        return Err("identity metadata".into());
    }
    utc_timestamp(d.get_str("verifiedAt")?)?;
    validate_evidence(db, d, user).await?;
    if d.contains_key("acceptedResponse") {
        let r: GlobalIdentityMutationResponse =
            bson::from_document(d.get_document("acceptedResponse")?.clone())?;
        if !valid_token(d.get_str("lastOperationIdempotencyKey")?)
            || d.get_str("linkId")? != r.link.link_id
            || long(d, "latestEventIndex") != r.event.event_index
            || d.get_str("latestEventHash")? != r.event.event_hash
            || d.get_str("status")? != r.link.status
        {
            return Err("stored identity receipt".into());
        }
        n.verify_identity_receipt(&r, &r.event.action)?;
    }
    Ok(())
}

fn identity_request(d: &Document, o: &Document) -> Result<(Value, String), Error> {
    let action = o.get_str("action")?;
    let month = o.get_str("effectivePeriod")?;
    let id = o.get_str("idempotencyKey")?;
    if !period(month) || !valid_token(id) || !matches!(action, "LINK" | "CORRECT" | "UNLINK") {
        return Err("identity action".into());
    }
    let mut body = json!({"effective_period":month});
    let unlink = action == "UNLINK";
    let version = if unlink { 0 } else { long(o, "keyVersion") };
    let (suite, commitment, consent, evidence, verified) = if unlink {
        ("", "", "", "", "")
    } else {
        let commit = o.get_str("networkIdentityCommitment")?;
        let hash = o.get_str("consentEvidenceCommitment")?;
        let at = o.get_str("verifiedAt")?;
        if version < 1
            || o.get_str("suite")? != SUITE
            || o.get_str("consentVersion")? != CONSENT
            || !valid_hash(commit)
            || !valid_hash(hash)
        {
            return Err("identity payload".into());
        }
        utc_timestamp(at)?;
        body["consent_version"] = json!(CONSENT);
        body["consent_evidence_commitment"] = json!(hash);
        body["verified_at"] = json!(at);
        (SUITE, commit, CONSENT, hash, at)
    };
    let hash = if action == "LINK" {
        body["key_version"] = json!(version);
        body["suite"] = json!(suite);
        body["network_identity_commitment"] = json!(commitment);
        sha256(&canonical(
            false,
            &[
                "myscoutee-registry-global-identity-link-payload-v1",
                &version.to_string(),
                suite,
                commitment,
                consent,
                evidence,
                verified,
                month,
            ],
        )?)
    } else {
        let link = d.get_str("linkId")?;
        let reason = o.get_str("reasonCommitment")?;
        if d.get_str("status")? != "ACTIVE" || !valid_hash(reason) {
            return Err("inactive link".into());
        }
        body["action"] = json!(action);
        body["link_id"] = json!(link);
        body["reason_commitment"] = json!(reason);
        if !unlink {
            body["replacement_key_version"] = json!(version);
            body["replacement_suite"] = json!(suite);
            body["replacement_commitment"] = json!(commitment);
        }
        sha256(&canonical(
            true,
            &[
                "myscoutee-registry-global-identity-link-action-payload-v1",
                action,
                link,
                &version.to_string(),
                suite,
                commitment,
                consent,
                evidence,
                verified,
                month,
                reason,
            ],
        )?)
    };
    Ok((body, hash))
}
fn scrub(d: &mut Document, now: &str) -> Result<(), Error> {
    let id = d.get_str("purgeTombstoneId")?.to_owned();
    let key = d.get_str("lastOperationIdempotencyKey")?.to_owned();
    d.remove("purgeTombstoneId");
    d.insert("localUserId", id);
    d.insert("purgeUnlinkIdempotencyKey", key);
    d.insert("purgedAt", now);
    d.insert("updatedAt", now);
    Ok(())
}

async fn complete(db: &Database, n: &Network, d: &mut Document) -> Result<(), Error> {
    let mut o = d.get_document("pendingOperation")?.clone();
    let (body, hash) = identity_request(d, &o)?;
    if hash != o.get_str("payloadHash")? {
        return Err("identity payload hash".into());
    }
    let unlink = o.get_str("action")? == "UNLINK";
    if !unlink {
        validate_evidence(db, &mut o, d.get_str("localUserId")?).await?;
    }
    let action = o.get_str("action")?;
    let id = o.get_str("idempotencyKey")?;
    let month = o.get_str("effectivePeriod")?;
    let r = n.mutate_identity(action, id, &hash, body).await?;
    let link = &r.link;
    let source = if unlink { &*d } else { &o };
    if r.event.period != month
        || link.status != if unlink { "UNLINKED" } else { "ACTIVE" }
        || (action == "LINK" && link.active_from_period != month)
        || (action != "LINK"
            && (link.link_id != d.get_str("linkId")?
                || link.active_from_period != d.get_str("activeFromPeriod")?))
        || link.inactive_from_period.as_deref().unwrap_or("") != if unlink { month } else { "" }
        || link.key_version != long(source, "keyVersion")
        || link.suite != source.get_str("suite")?
        || link.consent_version != source.get_str("consentVersion")?
        || link.verified_at != source.get_str("verifiedAt")?
    {
        return Err("identity response mismatch".into());
    }
    if !unlink {
        for field in [
            "keyVersion",
            "suite",
            "networkIdentityCommitment",
            "consentVersion",
            "consentEvidenceCommitment",
            "consentEvidenceNonce",
            "consentEvidence",
            "verifiedAt",
        ] {
            if let Some(value) = o.get(field) {
                d.insert(field, value.clone());
            } else {
                d.remove(field);
            }
        }
    }
    d.remove("inactiveFromPeriod");
    let receipt = bson::to_document(&r)?;
    d.extend(receipt.get_document("link")?.clone());
    d.insert("acceptedResponse", receipt);
    d.insert("lastOperationIdempotencyKey", id);
    d.remove("pendingOperation");
    let stamp = iso(OffsetDateTime::now_utc());
    d.insert("updatedAt", &stamp);
    if unlink && d.get_bool("purgeRequested") == Ok(true) {
        scrub(d, &stamp)?;
    }
    save_report(db, COLLECTION, d).await
}

async fn queue(
    db: &Database,
    n: &Network,
    d: &mut Document,
    mut o: Document,
    reason: Option<&str>,
) -> Result<(), Error> {
    if let Some(code) = reason {
        let hash = sha256(&canonical(
            false,
            &[
                "myscoutee-global-identity-reason-v1",
                code,
                o.get_str("createdAt")?,
                &identity_token("reason_")?,
            ],
        )?);
        o.insert("reasonCommitment", hash);
    }
    let (_, hash) = identity_request(d, &o)?;
    o.insert("payloadHash", hash);
    d.insert("updatedAt", o.get_str("createdAt")?);
    d.insert("pendingOperation", o);
    if d.contains_key("version") {
        save_report(db, COLLECTION, d).await?;
    } else {
        d.insert("version", 0i64);
        db.collection::<Document>(COLLECTION)
            .insert_one(&*d)
            .await?;
    }
    complete(db, n, d).await
}

async fn resume(db: &Database, n: &Network, d: &mut Document) -> Result<(), Error> {
    let user = d.get_str("localUserId")?.to_owned();
    validate_link(db, n, d, &user).await?;
    if d.contains_key("pendingOperation") {
        complete(db, n, d).await?;
    }
    if d.get_bool("purgeRequested") != Ok(true) || d.contains_key("purgedAt") {
        return Ok(());
    }
    let now = iso(OffsetDateTime::now_utc());
    if d.get_str("status")? == "ACTIVE" {
        return queue(db,n,d,doc!{"action":"UNLINK","idempotencyKey":identity_token("giunlink_")?,"effectivePeriod":&now[..7],"createdAt":&now},Some("ACCOUNT_PURGED")).await;
    }
    scrub(d, &now)?;
    save_report(db, COLLECTION, d).await
}

/// Save the unlink intent before trying to reach the registry.
pub async fn prepare_purge_unlink(db: &Database, user: &str, demo: bool) -> Result<(), Error> {
    let Some(mut d) = db
        .collection::<Document>(COLLECTION)
        .find_one(doc! {"localUserId":user})
        .sort(doc! {"updatedAt":-1})
        .await?
    else {
        return Ok(());
    };
    if d.get_bool("purgeRequested") != Ok(true) {
        let stamp = iso(OffsetDateTime::now_utc());
        d.insert("purgeRequested", true);
        d.insert("purgeRequestedAt", &stamp);
        d.insert("purgeTombstoneId", identity_token("gitomb_")?);
        d.insert("updatedAt", &stamp);
        save_report(db, COLLECTION, &mut d).await?;
    }
    let config = Registry::load(demo);
    let s = OperatorRegistry {
        db,
        config: &config,
        labels: &Default::default(),
        actor: "",
        accept: "en",
    };
    if let Ok(n) = s.reporting().await {
        let _ = resume(db, &n, &mut d).await;
    }
    Ok(())
}

pub(super) async fn retry_identity_links(db: &Database, n: &Network) -> Result<(), Error> {
    let links = db.collection::<Document>(COLLECTION);
    for mut q in [
        doc! {"pendingOperation":{"$ne":null}},
        doc! {"purgeRequested":true,"purgedAt":null,"pendingOperation":null},
    ] {
        q.insert("deploymentId", n.deployment_id());
        let mut cursor = links.find(q).sort(doc! {"updatedAt":1}).await?;
        while let Some(mut d) = cursor.try_next().await? {
            let _ = resume(db, n, &mut d).await;
        }
    }
    Ok(())
}

pub(super) async fn prepare_identity_links(
    db: &Database,
    n: &Network,
    key: &IdentityKey,
    month: &str,
    users: &[String],
) -> Result<(), Error> {
    let mut seen = HashSet::with_capacity(users.len());
    let mut ids = Vec::with_capacity(1024);
    for id in users {
        if !seen.insert(id) {
            continue;
        }
        ids.push(id.as_str());
        if ids.len() == 1024 {
            prepare_batch(db, n, key, month, &ids).await?;
            ids.clear();
        }
    }
    if !ids.is_empty() {
        prepare_batch(db, n, key, month, &ids).await?;
    }
    Ok(())
}

async fn prepare_batch(
    db: &Database,
    n: &Network,
    key: &IdentityKey,
    month: &str,
    ids: &[&str],
) -> Result<(), Error> {
    let filter = doc! {"userId":{"$in":ids.to_vec()}};
    let users: Vec<Document> = db
        .collection::<Document>("users")
        .find(filter.clone())
        .projection(doc! {"_id":0,"userId":1,"email":1})
        .await?
        .try_collect()
        .await?;
    if users.is_empty() {
        return Ok(());
    }
    let mut consents=db.collection::<Document>("privacyConsents").aggregate([
 doc!{"$match":filter},
 doc!{"$sort":{"userId":1,"updatedAtIso":-1}},
 doc!{"$group":{"_id":"$userId","revisionId":{"$first":"$revisionId"},"revisionVersion":{"$first":"$revisionVersion"},"acceptedAtIso":{"$first":"$acceptedAtIso"}}}
 ]).await?;
    let mut evidence = HashMap::with_capacity(users.len());
    while let Some(mut e) = consents.try_next().await? {
        let user = e.get_str("_id")?.to_owned();
        e.remove("_id");
        evidence.insert(user, e);
    }
    let mut rows = db
        .collection::<Document>(COLLECTION)
        .find(doc! {"deploymentId":n.deployment_id(),"localUserId":{"$in":ids.to_vec()}})
        .await?;
    let mut states = HashMap::with_capacity(users.len());
    while let Some(row) = rows.try_next().await? {
        states.insert(row.get_str("localUserId")?.to_owned(), row);
    }
    for u in users {
        let user = text(&u, "userId");
        let e = evidence.remove(user).ok_or("missing privacy acceptance")?;
        if user.is_empty()
            || text(&e, "revisionId").is_empty()
            || long(&e, "revisionVersion") < 1
            || text(&e, "acceptedAtIso").is_empty()
        {
            return Err("invalid acceptance".into());
        }
        let email = normalize_email(u.get_str("email")?)?;
        let mut state = states.remove(user);
        if let Some(d) = state.as_mut() {
            validate_link(db, n, d, user).await?;
            if d.get_bool("purgeRequested") == Ok(true) {
                return Err("identity being purged".into());
            }
            if d.contains_key("pendingOperation") {
                complete(db, n, d).await?;
                continue;
            }
            if d.get_str("status")? == "ACTIVE" && long(d, "keyVersion") == key.key_version {
                continue;
            }
        }
        let commitment = n.evaluate_identity(key, &email).await?;
        let stamp = iso(OffsetDateTime::now_utc());
        let mut d=state.unwrap_or_else(||doc!{"_id":ObjectId::new(),"schemaVersion":1,"localUserId":user,"deploymentId":n.deployment_id(),"registryScope":n.scope(),"status":"PENDING","createdAt":&stamp});
        let mut o = doc! {"keyVersion":key.key_version,"suite":SUITE,"networkIdentityCommitment":commitment,"effectivePeriod":month,"createdAt":&stamp};
        if d.get_str("status")? == "ACTIVE" {
            o.insert("action", "CORRECT");
            o.insert("idempotencyKey", identity_token("gicorrect_")?);
            for field in [
                "consentVersion",
                "consentEvidenceCommitment",
                "consentEvidenceNonce",
                "consentEvidence",
                "verifiedAt",
            ] {
                if let Some(value) = d.get(field) {
                    o.insert(field, value.clone());
                }
            }
            queue(db, n, &mut d, o, Some("KEY_ROTATION")).await?;
        } else {
            let nonce = identity_token("consent_")?;
            o.insert("action", "LINK");
            o.insert("idempotencyKey", identity_token("gilink_")?);
            o.insert("verifiedAt", stamp);
            o.insert("consentVersion", CONSENT);
            o.insert("consentEvidenceCommitment", evidence_hash(&e, &nonce)?);
            o.insert("consentEvidenceNonce", nonce);
            o.insert("consentEvidence", e);
            queue(db, n, &mut d, o, None).await?;
        }
    }
    Ok(())
}

pub fn start(
    real: Database,
    demo: Database,
    labels: [myscoutee_base::domain::localization::Cache; 2],
) {
    for (topic, initial_ms, interval_ms) in [
        ("GLOBAL_IDENTITY_LINK_RETRY", 90000, 300000),
        ("GLOBAL_IDENTITY_REPORTER", 120000, 3600000),
    ] {
        let labels = labels.clone();
        let real = real.clone();
        let demo = demo.clone();
        let (initial, interval) =
            super::operator_report_delivery::delays(topic, initial_ms, interval_ms);
        tokio::spawn(async move {
            let modes = [(real, Registry::load(false)), (demo, Registry::load(true))];
            tokio::time::sleep(initial).await;
            loop {
                for (db, config) in &modes {
                    let s = OperatorRegistry {
                        db,
                        config,
                        labels: &labels[usize::from(config.demo)],
                        actor: "",
                        accept: "en",
                    };
                    if let Ok(n) = s.reporting().await {
                        if topic == "GLOBAL_IDENTITY_LINK_RETRY" {
                            let _ = retry_identity_links(db, &n).await;
                        } else if s.synchronize_presence(&n, false).await.is_err() {
                            eprintln!(
                                "Global identity presence synchronization failed. The outbox will be retried."
                            );
                        }
                    }
                }
                tokio::time::sleep(interval).await;
            }
        });
    }
}
