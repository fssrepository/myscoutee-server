use super::{
    Network, registry_enrollment::digest, registry_global_identity::GlobalIdentityEvent,
    registry_local_store::valid_id, registry_preflight::VERSION,
};
use myscoutee_base::common::{
    bootstrap::Error,
    security::crypto::signatures::{canonical, sha256, utc_timestamp},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const PATH: &str = "/v1/global-identities/presence-batches";

#[derive(Serialize)]
pub(crate) struct PresenceChunk<'a> {
    pub deployment_id: &'a str,
    pub submission_id: &'a str,
    pub period: &'a str,
    pub revision: i64,
    #[serde(skip_serializing_if = "str::is_empty")]
    pub supersedes_batch_id: &'a str,
    pub reported_qmau_count: i64,
    pub key_version: i64,
    pub suite: &'a str,
    pub chunk_index: i64,
    pub chunk_count: i64,
    pub total_commitment_count: i64,
    pub commitment_set_hash: &'a str,
    pub network_identity_commitments: Vec<&'a str>,
    #[serde(skip)]
    pub idempotency_key: &'a str,
    #[serde(skip)]
    pub payload_hash: &'a str,
}
impl PresenceChunk<'_> {
    pub fn hash(&self) -> Result<String, Error> {
        let mut message = canonical(
            true,
            &[
                "myscoutee-registry-global-identity-presence-chunk-v2",
                self.submission_id,
                self.period,
                &self.revision.to_string(),
                self.supersedes_batch_id,
                &self.reported_qmau_count.to_string(),
                &self.key_version.to_string(),
                self.suite,
                &self.chunk_index.to_string(),
                &self.chunk_count.to_string(),
                &self.total_commitment_count.to_string(),
                self.commitment_set_hash,
                &self.network_identity_commitments.len().to_string(),
            ],
        )?;
        message.extend_from_slice(&canonical(false, &self.network_identity_commitments)?);
        Ok(sha256(&message))
    }
    pub fn request_hash(&self, scope: &str, timestamp: &str, nonce: &str) -> Result<String, Error> {
        digest(&[
            "myscoutee-registry-request-v1",
            "POST",
            PATH,
            VERSION,
            scope,
            self.deployment_id,
            timestamp,
            nonce,
            self.idempotency_key,
            self.payload_hash,
        ])
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all(serialize = "camelCase"))]
pub(crate) struct GlobalIdentityDedupSnapshot {
    #[serde(alias = "protocolVersion")]
    pub protocol_version: String,
    #[serde(alias = "registryScope")]
    pub registry_scope: String,
    pub period: String,
    pub revision: i64,
    #[serde(alias = "reportedQmauCount")]
    pub reported_qmau_count: i64,
    #[serde(alias = "linkedObservationCount")]
    pub linked_observation_count: i64,
    #[serde(alias = "globallyUniqueLinkedCount")]
    pub globally_unique_linked_count: i64,
    #[serde(alias = "unlinkedQmauCount")]
    pub unlinked_qmau_count: i64,
    #[serde(alias = "deduplicatedNetworkQmau")]
    pub deduplicated_network_qmau: i64,
    #[serde(alias = "duplicateReduction")]
    pub duplicate_reduction: i64,
    #[serde(alias = "coveredDeploymentCount")]
    pub covered_deployment_count: i64,
    #[serde(alias = "aggregateCommitment")]
    pub aggregate_commitment: String,
    #[serde(alias = "throughEventIndex")]
    pub through_event_index: i64,
    #[serde(alias = "throughEventHash")]
    pub through_event_hash: String,
    #[serde(alias = "generatedAt")]
    pub generated_at: String,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all(serialize = "camelCase"))]
pub(crate) struct GlobalIdentityPresenceBatchResponse {
    #[serde(alias = "protocolVersion")]
    pub protocol_version: String,
    #[serde(alias = "registryScope")]
    pub registry_scope: String,
    #[serde(alias = "submissionId")]
    pub submission_id: String,
    #[serde(alias = "deploymentId")]
    pub deployment_id: String,
    pub period: String,
    pub revision: i64,
    #[serde(alias = "chunkIndex")]
    pub chunk_index: i64,
    #[serde(alias = "chunkCount")]
    pub chunk_count: i64,
    #[serde(alias = "receivedChunkCount")]
    pub received_chunk_count: i64,
    #[serde(alias = "totalCommitmentCount")]
    pub total_commitment_count: i64,
    #[serde(alias = "commitmentSetHash")]
    pub commitment_set_hash: String,
    pub complete: bool,
    #[serde(alias = "batchId")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub batch_id: Option<String>,
    #[serde(alias = "linkedCount")]
    pub linked_count: i64,
    #[serde(alias = "unlinkedCount")]
    pub unlinked_count: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event: Option<GlobalIdentityEvent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<GlobalIdentityDedupSnapshot>,
    #[serde(alias = "requestHash")]
    pub request_hash: String,
    #[serde(alias = "payloadHash")]
    pub payload_hash: String,
    #[serde(alias = "acceptedAt")]
    pub accepted_at: String,
    #[serde(alias = "registryKeyId")]
    pub registry_key_id: String,
    #[serde(alias = "registryPublicKey")]
    pub registry_public_key: String,
    #[serde(alias = "receiptHash")]
    pub receipt_hash: String,
    #[serde(alias = "receiptSignature")]
    pub receipt_signature: String,
    pub duplicate: bool,
}

impl Network {
    pub(crate) fn sign_presence(&self, q: &PresenceChunk<'_>) -> Result<Value, Error> {
        self.node.request(
            PATH,
            self.scope(),
            self.deployment_id(),
            q.idempotency_key,
            q.payload_hash,
            serde_json::to_value(q)?,
        )
    }
    pub(crate) async fn submit_presence(
        &self,
        body: &Value,
    ) -> Result<GlobalIdentityPresenceBatchResponse, Error> {
        self.client.post(PATH, body).await
    }
    pub(crate) fn verify_presence(
        &self,
        q: &PresenceChunk<'_>,
        hashes: &[String],
        r: &GlobalIdentityPresenceBatchResponse,
    ) -> Result<(), Error> {
        if r.protocol_version != VERSION
            || r.registry_scope != self.scope()
            || r.deployment_id != self.deployment_id()
            || r.submission_id != q.submission_id
            || r.period != q.period
            || r.revision != q.revision
            || r.chunk_index != q.chunk_index
            || r.chunk_count != q.chunk_count
            || r.received_chunk_count <= q.chunk_index
            || r.received_chunk_count > q.chunk_count
            || r.total_commitment_count != q.total_commitment_count
            || r.commitment_set_hash != q.commitment_set_hash
            || !hashes.contains(&r.request_hash)
            || r.payload_hash != q.payload_hash
            || r.registry_key_id != self.key_id()
            || r.registry_public_key
                != self
                    .state
                    .registration
                    .as_ref()
                    .unwrap()
                    .receipt
                    .registry_public_key
            || r.complete != (r.received_chunk_count == r.chunk_count)
        {
            return Err("presence receipt mismatch".into());
        }
        utc_timestamp(&r.accepted_at)?;
        let batch = r.batch_id.as_deref().unwrap_or("");
        let event_hash = r
            .event
            .as_ref()
            .map(|e| e.event_hash.as_str())
            .unwrap_or("");
        let msg = canonical(
            true,
            &[
                "myscoutee-registry-global-identity-presence-chunk-receipt-v2",
                VERSION,
                self.scope(),
                self.deployment_id(),
                &r.submission_id,
                &r.period,
                &r.revision.to_string(),
                &r.chunk_index.to_string(),
                &r.chunk_count.to_string(),
                &r.received_chunk_count.to_string(),
                &r.total_commitment_count.to_string(),
                &r.commitment_set_hash,
                &r.request_hash,
                &r.payload_hash,
                &r.accepted_at,
                &r.complete.to_string(),
                batch,
                event_hash,
                self.key_id(),
            ],
        )?;
        if r.receipt_hash != sha256(&msg) || !self.key.verify_base64(&msg, &r.receipt_signature)? {
            return Err("presence signature".into());
        }
        if !r.complete {
            if !batch.is_empty()
                || r.linked_count != 0
                || r.unlinked_count != 0
                || r.event.is_some()
                || r.snapshot.is_some()
            {
                return Err("partial presence".into());
            }
            return Ok(());
        }
        let e = r.event.as_ref().ok_or("presence event")?;
        let s = r.snapshot.as_ref().ok_or("presence snapshot")?;
        if r.linked_count != q.total_commitment_count
            || r.unlinked_count != q.reported_qmau_count - q.total_commitment_count
            || !valid_id(batch, "batch_")
            || e.period != q.period
        {
            return Err("presence totals".into());
        }
        self.verify_identity_event(e, "QUALIFIED_PRESENCE")?;
        if s.protocol_version != VERSION
            || s.registry_scope != self.scope()
            || s.period != e.period
            || s.revision <= 0
            || s.linked_observation_count < 0
            || s.globally_unique_linked_count < 0
            || s.unlinked_qmau_count < 0
            || s.covered_deployment_count <= 0
            || s.reported_qmau_count != e.reported_count
            || s.deduplicated_network_qmau != e.deduplicated_count
            || s.reported_qmau_count - s.unlinked_qmau_count != s.linked_observation_count
            || s.deduplicated_network_qmau - s.unlinked_qmau_count != s.globally_unique_linked_count
            || s.duplicate_reduction != e.reported_count - e.deduplicated_count
            || s.through_event_index != e.event_index
            || s.through_event_hash != e.event_hash
            || s.generated_at != e.accepted_at
            || s.aggregate_commitment != e.aggregate_commitment
        {
            return Err("invalid signed presence snapshot".into());
        }
        Ok(())
    }
}
