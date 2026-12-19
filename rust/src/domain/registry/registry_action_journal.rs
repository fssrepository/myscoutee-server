use super::{
    Action, Network,
    NetworkError::{self, Local},
    registry_enrollment::digest,
    registry_local_store::{read, token, valid_token, write},
    registry_operator_actions::{ActionReceipt, PATH, nullable},
    registry_operator_network::ZERO,
    registry_preflight::VERSION,
};
use myscoutee_base::common::security::crypto::signatures::{canonical, utc_timestamp, valid_hash};
use serde::{Deserialize, Serialize};
use tokio::task::spawn_blocking;

#[derive(Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Entry {
    pub schema_version: i32,
    pub protocol_version: String,
    pub registry_scope: String,
    pub deployment_id: String,
    pub request_timestamp: String,
    pub nonce: String,
    pub request_signature: String,
    #[serde(flatten)]
    pub command: Action,
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "String::is_empty"
    )]
    pub client_token_hash: String,
    pub payload_hash: String,
    pub receipt: ActionReceipt,
}
impl Entry {
    pub fn boundary(&self) -> bool {
        self.command.structured() || self.receipt.token_claim()
    }
    pub fn action(&self) -> &str {
        &self.command.action
    }
}
impl Network {
    pub(super) fn verify_entry(&self, e: &Entry) -> Result<(), NetworkError> {
        if e.schema_version != 1
            || e.protocol_version != VERSION
            || e.registry_scope != self.state.registry_scope
            || e.deployment_id != self.deployment_id()
            || utc_timestamp(&e.request_timestamp).is_err()
            || !valid_token(&e.nonce)
            || !valid_token(&e.command.idempotency_key)
            || !e.client_token_hash.is_empty() && !valid_hash(&e.client_token_hash)
            || e.command.payload(&e.client_token_hash).map_err(|_| Local)? != e.payload_hash
        {
            return Err(Local);
        }
        let signed = canonical(
            false,
            &[
                "myscoutee-registry-request-v1",
                "POST",
                PATH,
                VERSION,
                &e.registry_scope,
                &e.deployment_id,
                &e.request_timestamp,
                &e.nonce,
                &e.command.idempotency_key,
                &e.payload_hash,
            ],
        )
        .map_err(|_| Local)?;
        if !self.node.verify(&signed, &e.request_signature) {
            return Err(Local);
        }
        self.verify_action(
            &e.command,
            &e.payload_hash,
            &e.client_token_hash,
            true,
            &e.receipt,
        )
        .map_err(|_| Local)
    }
    pub(super) async fn save_entry(&self, e: Entry) -> Result<Entry, NetworkError> {
        let file = self
            .store
            .0
            .join("receipts")
            .join(format!("operator-action-{}.json", e.receipt.action_id));
        let (entry, existing) = spawn_blocking(move || {
            let old = read::<Entry>(&file).map_err(|_| Local)?;
            if old.is_none() {
                write(&file, &e, false).map_err(|_| Local)?
            }
            Ok::<_, NetworkError>((e, old))
        })
        .await
        .map_err(|_| Local)??;
        if let Some(mut old) = existing {
            self.verify_entry(&old)?;
            old.nonce.clone_from(&entry.nonce);
            old.request_timestamp.clone_from(&entry.request_timestamp);
            old.request_signature.clone_from(&entry.request_signature);
            if old != entry {
                return Err(Local);
            }
        }
        Ok(entry)
    }
    pub(super) async fn journal(&self) -> Result<Vec<Entry>, NetworkError> {
        let dir = self.store.0.join("receipts");
        let mut entries = spawn_blocking(move || {
            let mut entries = Vec::new();
            for file in std::fs::read_dir(dir).map_err(|_| Local)? {
                let file = file.map_err(|_| Local)?;
                let name = file.file_name();
                let Some(name) = name.to_str() else { continue };
                if !name.starts_with("operator-action-") || !name.ends_with(".json") {
                    continue;
                }
                let e = read::<Entry>(&file.path())
                    .map_err(|_| Local)?
                    .ok_or(Local)?;
                if name != format!("operator-action-{}.json", e.receipt.action_id) {
                    return Err(Local);
                }
                entries.push(e);
            }
            Ok::<_, NetworkError>(entries)
        })
        .await
        .map_err(|_| Local)??;
        for entry in &entries {
            self.verify_entry(entry)?
        }
        entries.sort_unstable_by_key(|e| e.receipt.audit_index);
        Ok(entries)
    }
    pub(super) async fn action_key(
        &self,
        q: &Action,
        hash: &str,
        token_hash: &str,
    ) -> Result<String, NetworkError> {
        let action = q.action.as_str();
        if action == "issue-client-token" {
            return token("operator_").map_err(|_| Local);
        }
        let entries = self.journal().await?;
        let scope = &self.state.registry_scope;
        let id = self.deployment_id();
        let mut boundary = &self.state.registration_idempotency_key;
        let key = |prefix: &str, parts: &[&str]| -> Result<String, NetworkError> {
            Ok(format!("{prefix}{}", &digest(parts)?[7..]))
        };
        let (prefix, reference) = match action {
            "claim" => {
                if let Some(e) = entries
                    .iter()
                    .rev()
                    .find(|e| e.boundary() || e.action() == "withdraw-claim")
                {
                    if e.command.structured() && hash == e.payload_hash {
                        return Ok(e.command.idempotency_key.clone());
                    }
                    boundary = &e.receipt.audit_hash;
                }
                return key(
                    "claim_",
                    &[
                        "myscoutee-registry-operator-claim-idempotency-v1",
                        scope,
                        id,
                        hash,
                        boundary,
                    ],
                );
            }
            "deactivate-deployment" | "reactivate-deployment" => {
                if let Some(e) = entries.iter().rev().find(|e| {
                    matches!(
                        e.action(),
                        "deactivate-deployment" | "reactivate-deployment"
                    )
                }) {
                    if e.action() == action && hash == e.payload_hash {
                        return Ok(e.command.idempotency_key.clone());
                    }
                    boundary = &e.receipt.audit_hash;
                }
                return key(
                    if action == "deactivate-deployment" {
                        "deactivate_"
                    } else {
                        "reactivate_"
                    },
                    &[
                        "myscoutee-registry-operator-lifecycle-idempotency-v1",
                        scope,
                        id,
                        action,
                        boundary,
                        hash,
                    ],
                );
            }
            "withdraw-claim" => {
                let mut reference = ZERO.to_owned();
                for e in entries.iter().rev() {
                    if e.boundary() {
                        let r = &e.receipt;
                        reference =
                            digest(&[&r.action_id, &r.audit_index.to_string(), &r.audit_hash])?;
                        break;
                    }
                    if e.action() == action && hash == e.payload_hash {
                        return Ok(e.command.idempotency_key.clone());
                    }
                }
                ("withdraw_", reference)
            }
            "redeem-client-token" => ("redeem_", token_hash.to_owned()),
            "revoke-client-token" => ("revoke_token_", q.token_id.clone()),
            "revoke-group-link" => ("revoke_link_", q.link_id.clone()),
            _ => return Err(NetworkError::Input),
        };
        if action != "withdraw-claim"
            && let Some(e) = entries
                .iter()
                .find(|e| e.action() == action && hash == e.payload_hash)
        {
            return Ok(e.command.idempotency_key.clone());
        }
        key(
            prefix,
            &[
                "myscoutee-registry-operator-reference-idempotency-v1",
                scope,
                id,
                action,
                &reference,
                hash,
            ],
        )
    }
}
