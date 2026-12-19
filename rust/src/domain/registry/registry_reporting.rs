use super::{
    Network,
    registry_enrollment::digest,
    registry_local_store::{BatchResponse, period, read, valid_id},
    registry_preflight::VERSION,
};
use myscoutee_base::common::{
    bootstrap::Error,
    security::crypto::signatures::{canonical, sha256, utc_timestamp, valid_hash},
};
use serde_json::{Value, json};

const PATH: &str = "/v1/mau/batches";
pub const KIND: &str = "monthly-qmau";
pub const RULESET: &str = "qmau-v1";

pub fn measurement_key() -> Result<String, Error> {
    super::registry_local_store::token("qmau_")
}

pub struct MauBatch<'a> {
    pub period: &'a str,
    pub revision: i64,
    pub supersedes: &'a str,
    pub count: i64,
    pub commitment: &'a str,
    pub idempotency_key: &'a str,
}

impl MauBatch<'_> {
    pub fn payload_hash(&self) -> Result<String, Error> {
        if !period(self.period)
            || self.revision < 1
            || self.count < 0
            || !valid_hash(self.commitment)
            || self.idempotency_key.trim().is_empty()
            || (if self.revision == 1 {
                !self.supersedes.is_empty()
            } else {
                !valid_id(self.supersedes, "batch_")
            })
        {
            return Err("invalid measurement batch".into());
        }
        Ok(sha256(&canonical(
            true,
            &[
                "myscoutee-registry-qmau-batch-payload-v1",
                KIND,
                self.period,
                RULESET,
                &self.count.to_string(),
                self.commitment,
                &self.revision.to_string(),
                self.supersedes,
            ],
        )?))
    }
}

impl Network {
    // Reporting must not resume enrollment or recreate missing signed evidence.
    pub fn verify_reporting(
        &self,
        version: &str,
        key_id: &str,
        fingerprint: &str,
        batch_id: &str,
    ) -> Result<(), Error> {
        let b = self
            .state
            .installation_batch
            .as_ref()
            .ok_or("installation")?;
        if version != VERSION
            || key_id != self.key_id()
            || fingerprint != self.state.public_key_fingerprint
            || batch_id != b.batch_id
        {
            return Err("registry selection".into());
        }
        self.state
            .verify_installation(&self.key, &self.state.installation_hash()?.1, b)?;
        let file = self
            .store
            .0
            .join("receipts")
            .join(format!("installation-test-{batch_id}.json"));
        if read::<BatchResponse>(&file)?.as_ref() != Some(b) {
            return Err("installation receipt".into());
        }
        Ok(())
    }
    pub fn retry_delay(&self) -> std::time::Duration {
        self.client.config.retry_delay
    }
    pub fn sign_mau(&self, q: &MauBatch<'_>, hash: &str) -> Result<Value, Error> {
        let mut body = json!({"deployment_id":self.deployment_id(),"kind":KIND,"period":q.period,"ruleset_version":RULESET,"qualified_mau_count":q.count,"commitment_hash":q.commitment,"revision":q.revision});
        if !q.supersedes.is_empty() {
            body["supersedes_batch_id"] = json!(q.supersedes);
        }
        self.node.request(
            PATH,
            self.scope(),
            self.deployment_id(),
            q.idempotency_key,
            hash,
            body,
        )
    }
    pub(crate) async fn submit_mau(&self, body: &Value) -> Result<BatchResponse, Error> {
        self.client.post(PATH, body).await
    }
    pub(crate) fn verify_mau(
        &self,
        q: &MauBatch<'_>,
        hash: &str,
        b: &BatchResponse,
    ) -> Result<(), Error> {
        let r = &b.receipt;
        if b.protocol_version != VERSION
            || b.registry_scope != self.scope()
            || b.deployment_id != self.deployment_id()
            || b.idempotency_key != q.idempotency_key
            || !valid_id(&b.batch_id, "batch_")
            || r.registry_scope != self.scope()
            || r.ledger_index <= 0
            || r.kind != KIND
            || r.ruleset_version != RULESET
            || r.period != q.period
            || r.qualified_mau_count != q.count
            || r.commitment_hash.as_deref() != Some(q.commitment)
            || r.revision != Some(q.revision)
            || r.supersedes_batch_id.as_deref().unwrap_or("") != q.supersedes
            || r.batch_hash != hash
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
            return Err("invalid measurement receipt".into());
        }
        let index = r.ledger_index.to_string();
        let count = q.count.to_string();
        let entry = digest(&[
            "myscoutee-registry-ledger-entry-v1",
            VERSION,
            self.scope(),
            &index,
            "QMAU_BATCH_ACCEPTED",
            self.deployment_id(),
            &b.batch_id,
            KIND,
            q.period,
            RULESET,
            &count,
            hash,
            &r.previous_entry_hash,
            &r.accepted_at,
        ])?;
        let msg = canonical(
            true,
            &[
                "myscoutee-registry-qmau-receipt-v1",
                VERSION,
                self.scope(),
                &b.batch_id,
                self.deployment_id(),
                &index,
                &entry,
                &r.previous_entry_hash,
                hash,
                KIND,
                q.period,
                RULESET,
                &count,
                q.commitment,
                &q.revision.to_string(),
                q.supersedes,
                &r.accepted_at,
                &r.checkpoint_date,
                &r.registry_key_id,
            ],
        )?;
        if r.entry_hash != entry || !self.key.verify_base64(&msg, &r.signature)? {
            return Err("measurement ledger or signature".into());
        }
        Ok(())
    }
}
