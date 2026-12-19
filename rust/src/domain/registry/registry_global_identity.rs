pub(crate) use super::registry_local_store::{
    period, token as identity_token, valid_id, valid_token,
};
use super::{Network, registry_enrollment::digest, registry_preflight::VERSION};
use myscoutee_base::common::{
    bootstrap::Error,
    security::crypto::signatures::{canonical, utc_timestamp, valid_hash},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

// The registry uses snake_case on the wire and Spring Data stores Java record names.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all(serialize = "camelCase"))]
pub(crate) struct GlobalIdentityLink {
    #[serde(alias = "linkId")]
    pub link_id: String,
    #[serde(alias = "deploymentId")]
    pub deployment_id: String,
    pub status: String,
    #[serde(alias = "keyVersion")]
    pub key_version: i64,
    pub suite: String,
    #[serde(alias = "activeFromPeriod")]
    pub active_from_period: String,
    #[serde(alias = "inactiveFromPeriod")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inactive_from_period: Option<String>,
    #[serde(alias = "consentVersion")]
    pub consent_version: String,
    #[serde(alias = "verifiedAt")]
    pub verified_at: String,
    #[serde(alias = "latestEventIndex")]
    pub latest_event_index: i64,
    #[serde(alias = "latestEventHash")]
    pub latest_event_hash: String,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all(serialize = "camelCase"))]
pub(crate) struct GlobalIdentityEvent {
    #[serde(alias = "eventIndex")]
    pub event_index: i64,
    #[serde(alias = "eventId")]
    pub event_id: String,
    pub action: String,
    #[serde(alias = "deploymentId")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deployment_id: Option<String>,
    pub period: String,
    #[serde(alias = "aggregateCommitment")]
    pub aggregate_commitment: String,
    #[serde(alias = "reportedCount")]
    pub reported_count: i64,
    #[serde(alias = "deduplicatedCount")]
    pub deduplicated_count: i64,
    #[serde(alias = "acceptedAt")]
    pub accepted_at: String,
    #[serde(alias = "previousEventHash")]
    pub previous_event_hash: String,
    #[serde(alias = "eventHash")]
    pub event_hash: String,
    #[serde(alias = "registryScope")]
    pub registry_scope: String,
    #[serde(alias = "registryKeyId")]
    pub registry_key_id: String,
    pub signature: String,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all(serialize = "camelCase"))]
pub(crate) struct GlobalIdentityMutationResponse {
    #[serde(alias = "protocolVersion")]
    pub protocol_version: String,
    #[serde(alias = "registryScope")]
    pub registry_scope: String,
    pub link: GlobalIdentityLink,
    pub event: GlobalIdentityEvent,
    #[serde(alias = "registryPublicKey")]
    pub registry_public_key: String,
    pub duplicate: bool,
}

impl Network {
    pub(crate) fn verify_identity_event(
        &self,
        e: &GlobalIdentityEvent,
        action: &str,
    ) -> Result<(), Error> {
        if e.event_index <= 0
            || e.action != action
            || e.deployment_id.as_deref() != Some(self.deployment_id())
            || e.registry_scope != self.scope()
            || e.registry_key_id != self.key_id()
            || e.deduplicated_count < 0
            || e.reported_count < e.deduplicated_count
            || !valid_hash(&e.aggregate_commitment)
            || !valid_token(&e.event_id)
            || !period(&e.period)
            || !valid_hash(&e.previous_event_hash)
        {
            return Err("identity event".into());
        }
        utc_timestamp(&e.accepted_at)?;
        let hash = digest(&[
            "myscoutee-registry-global-identity-event-v1",
            &e.event_index.to_string(),
            &e.event_id,
            action,
            self.deployment_id(),
            &e.period,
            &e.aggregate_commitment,
            &e.reported_count.to_string(),
            &e.deduplicated_count.to_string(),
            &e.accepted_at,
            &e.previous_event_hash,
            self.scope(),
            self.key_id(),
        ])?;
        let receipt = canonical(
            false,
            &[
                "myscoutee-registry-global-identity-event-receipt-v1",
                &hash,
                self.key_id(),
            ],
        )?;
        if hash != e.event_hash || !self.key.verify_base64(&receipt, &e.signature)? {
            return Err("identity event signature".into());
        }
        Ok(())
    }
    pub(crate) fn verify_identity_receipt(
        &self,
        r: &GlobalIdentityMutationResponse,
        action: &str,
    ) -> Result<(), Error> {
        if r.protocol_version != VERSION
            || r.registry_scope != self.scope()
            || r.registry_public_key
                != self
                    .state
                    .registration
                    .as_ref()
                    .unwrap()
                    .receipt
                    .registry_public_key
            || !valid_token(&r.link.link_id)
            || r.link.deployment_id != self.deployment_id()
            || r.link.latest_event_index != r.event.event_index
            || r.link.latest_event_hash != r.event.event_hash
        {
            return Err("identity receipt".into());
        }
        self.verify_identity_event(&r.event, action)
    }
    pub(crate) async fn mutate_identity(
        &self,
        action: &str,
        key: &str,
        hash: &str,
        mut payload: Value,
    ) -> Result<GlobalIdentityMutationResponse, Error> {
        let path = if action == "LINK" {
            "/v1/global-identities/links"
        } else {
            "/v1/global-identities/link-actions"
        };
        payload["deployment_id"] = json!(self.deployment_id());
        let body =
            self.node
                .request(path, self.scope(), self.deployment_id(), key, hash, payload)?;
        let r = self.client.post(path, &body).await?;
        self.verify_identity_receipt(&r, action)?;
        Ok(r)
    }
}
