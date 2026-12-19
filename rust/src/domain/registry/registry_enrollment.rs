use super::{
    Client, Registry, Signer,
    registry_local_store::{
        BatchResponse, EnrollmentFailure as Failure, LocalState, LocalStore, RegistrationResponse,
        RegistrationState, token, valid_id,
    },
    registry_preflight::{VERSION, registry_key_id},
    valid_scope,
};
use myscoutee_base::common::{
    bootstrap::Error,
    iso,
    security::crypto::signatures::{
        PublicKey, canonical, sha256, standard_base64, utc_timestamp, valid_hash,
    },
};
use serde_json::{Value, json};
use time::OffsetDateTime;
use tokio::task::spawn_blocking;

const REGISTER: &str = "/v1/deployments/register";
const BATCH: &str = "/v1/mau/batches";
const INSTALLATION: &str = "installation-test";
const RULESET: &str = "installation-test-v1";

pub struct Enrollment {
    pub deployment_id: String,
    pub batch_id: String,
    pub accepted_at: String,
    pub ledger_index: i64,
    pub duplicate: bool,
}

pub(super) fn digest(fields: &[&str]) -> Result<String, Error> {
    Ok(sha256(&canonical(false, fields)?))
}
impl Signer {
    pub(super) fn request(
        &self,
        path: &str,
        scope: &str,
        id: &str,
        key: &str,
        hash: &str,
        mut payload: Value,
    ) -> Result<Value, Error> {
        let timestamp = iso(OffsetDateTime::now_utc());
        let nonce = token("nonce_")?;
        let signature = self.sign(&canonical(
            false,
            &[
                "myscoutee-registry-request-v1",
                "POST",
                path,
                VERSION,
                scope,
                id,
                &timestamp,
                &nonce,
                key,
                hash,
            ],
        )?);
        payload["protocol_version"] = json!(VERSION);
        payload["registry_scope"] = json!(scope);
        payload["timestamp"] = json!(timestamp);
        payload["nonce"] = json!(nonce);
        payload["idempotency_key"] = json!(key);
        payload["payload_hash"] = json!(hash);
        payload["signature"] = json!(signature);
        Ok(payload)
    }
}
impl LocalState {
    fn registration_request(&self, n: &Signer) -> Result<Value, Error> {
        let hash = digest(&[
            "myscoutee-registry-registration-payload-v1",
            "Ed25519",
            &n.public_key,
            &self.registration_software_version,
        ])?;
        n.request(REGISTER,&self.registry_scope,&n.fingerprint,&self.registration_idempotency_key,&hash,json!({"key_algorithm":"Ed25519","public_key":n.public_key,"software_version":self.registration_software_version}))
    }
    pub(super) fn verify_registration(
        &self,
        c: &Registry,
        r: &RegistrationResponse,
    ) -> Result<(PublicKey, String), Failure> {
        if r.protocol_version != VERSION
            || r.registry_scope != self.registry_scope
            || !valid_id(&r.deployment_id, "dep_")
            || utc_timestamp(&r.registered_at).is_err()
            || r.public_key_fingerprint != self.public_key_fingerprint
        {
            return Err(Failure::Invalid);
        }
        let der = standard_base64(&r.registry_public_key).map_err(|_| Failure::Trust)?;
        let key = PublicKey::parse(&der).map_err(|_| Failure::Trust)?;
        let fingerprint = sha256(&der);
        if key.to_der() != der
            || r.registry_key_id != registry_key_id(&fingerprint)
            || !c.expected_fingerprint.is_empty() && c.expected_fingerprint != fingerprint
            || self
                .trusted_registry_key_fingerprint
                .as_ref()
                .is_some_and(|f| f != &fingerprint)
            || c.expected_fingerprint.is_empty()
                && self.trusted_registry_key_fingerprint.is_none()
                && !c.trust_on_first_use
        {
            return Err(Failure::Trust);
        }
        let msg = canonical(
            false,
            &[
                "myscoutee-registry-registration-receipt-v1",
                VERSION,
                &self.registry_scope,
                &r.deployment_id,
                &self.public_key_fingerprint,
                &r.registered_at,
                &r.registry_key_id,
            ],
        )
        .map_err(|_| Failure::Invalid)?;
        if !key
            .verify_base64(&msg, &r.receipt_signature)
            .unwrap_or(false)
        {
            return Err(Failure::Invalid);
        }
        Ok((key, fingerprint))
    }
    pub(super) fn installation_hash(&self) -> Result<(String, String), Error> {
        let commitment = digest(&[
            "myscoutee-registry-installation-test-v1",
            self.deployment_id
                .as_deref()
                .ok_or("missing registration")?,
            &self.installation_idempotency_key,
        ])?;
        let hash = digest(&[
            "myscoutee-registry-mau-batch-payload-v1",
            INSTALLATION,
            &self.installation_period,
            RULESET,
            "0",
            &commitment,
        ])?;
        Ok((commitment, hash))
    }
    pub(super) fn verify_installation(
        &self,
        key: &PublicKey,
        hash: &str,
        b: &BatchResponse,
    ) -> Result<(), Error> {
        let reg = &self
            .registration
            .as_ref()
            .ok_or("missing registration")?
            .receipt;
        let r = &b.receipt;
        if b.protocol_version != VERSION
            || b.registry_scope != self.registry_scope
            || !valid_id(&b.batch_id, "batch_")
            || b.deployment_id != reg.deployment_id
            || b.idempotency_key != self.installation_idempotency_key
            || r.registry_scope != self.registry_scope
            || r.ledger_index <= 0
            || r.qualified_mau_count != 0
            || r.kind != INSTALLATION
            || r.ruleset_version != RULESET
            || r.period != self.installation_period
            || r.batch_hash != hash
            || !valid_hash(&r.previous_entry_hash)
            || utc_timestamp(&r.accepted_at)?.date().to_string() != r.checkpoint_date
            || r.registry_key_id != reg.registry_key_id
            || r.registry_public_key != reg.registry_public_key
        {
            return Err("invalid installation receipt".into());
        }
        let index = r.ledger_index.to_string();
        let entry = digest(&[
            "myscoutee-registry-ledger-entry-v1",
            VERSION,
            &self.registry_scope,
            &index,
            "INSTALLATION_TEST_BATCH_ACCEPTED",
            &b.deployment_id,
            &b.batch_id,
            INSTALLATION,
            &r.period,
            RULESET,
            "0",
            hash,
            &r.previous_entry_hash,
            &r.accepted_at,
        ])?;
        let msg = canonical(
            false,
            &[
                "myscoutee-registry-mau-receipt-v1",
                VERSION,
                &self.registry_scope,
                &b.batch_id,
                &b.deployment_id,
                &index,
                &entry,
                &r.previous_entry_hash,
                hash,
                INSTALLATION,
                &r.period,
                RULESET,
                "0",
                &r.accepted_at,
                &r.checkpoint_date,
                &r.registry_key_id,
            ],
        )?;
        if r.entry_hash != entry || !key.verify_base64(&msg, &r.signature)? {
            return Err("invalid registry ledger or signature".into());
        }
        Ok(())
    }
}
impl Client {
    pub async fn enroll(&self, node: Signer, create: bool) -> Result<Enrollment, Failure> {
        use Failure::{Invalid, Unavailable};
        let c = self.config.clone();
        if !c.confirmed || !valid_scope(&c.scope) {
            return Err(Invalid);
        }
        let (store, mut s, node) = spawn_blocking(move || {
            let store = LocalStore::open(&c.state_dir).map_err(|_| Invalid)?;
            let s = store.load(&c, &node, create)?;
            Ok::<_, Failure>((store, s, node))
        })
        .await
        .map_err(|_| Invalid)??;
        let existing = s.registration.is_some();
        if !existing {
            let req = s.registration_request(&node).map_err(|_| Invalid)?;
            let receipt = self
                .post::<RegistrationResponse>(REGISTER, &req)
                .await
                .map_err(|_| Unavailable)?;
            s.registration = Some(RegistrationState { receipt })
        }
        let receipt = &s.registration.as_ref().ok_or(Invalid)?.receipt;
        let (key, fingerprint) = s.verify_registration(&self.config, receipt)?;
        let duplicate = existing || receipt.duplicate;
        let id = receipt.deployment_id.clone();
        let (store, mut s) = if existing {
            (store, s)
        } else {
            s.deployment_id = Some(id.clone());
            s.trusted_registry_key_fingerprint = Some(fingerprint);
            spawn_blocking(move || {
                store.save(&mut s, true).map_err(|_| Invalid)?;
                Ok::<_, Failure>((store, s))
            })
            .await
            .map_err(|_| Invalid)??
        };
        let (commitment, hash) = s.installation_hash().map_err(|_| Invalid)?;
        let saved = s.installation_batch.is_some();
        if !saved {
            let payload = json!({"deployment_id":id,"kind":INSTALLATION,"period":s.installation_period,"ruleset_version":RULESET,"qualified_mau_count":0,"commitment_hash":commitment});
            let req = node
                .request(
                    BATCH,
                    &s.registry_scope,
                    &id,
                    &s.installation_idempotency_key,
                    &hash,
                    payload,
                )
                .map_err(|_| Invalid)?;
            s.installation_batch = Some(self.post(BATCH, &req).await.map_err(|_| Unavailable)?);
        }
        let (outcome, state, store, key) = spawn_blocking(move || {
            let b = s.installation_batch.as_ref().ok_or(Invalid)?;
            s.verify_installation(&key, &hash, b).map_err(|_| Invalid)?;
            store.installation(b, saved).map_err(|_| Invalid)?;
            let outcome = Enrollment {
                deployment_id: id,
                batch_id: b.batch_id.clone(),
                accepted_at: b.receipt.accepted_at.clone(),
                ledger_index: b.receipt.ledger_index,
                duplicate,
            };
            if !saved {
                store.save(&mut s, true).map_err(|_| Invalid)?
            }
            Ok::<_, Failure>((outcome, s, store, key))
        })
        .await
        .map_err(|_| Invalid)??;
        let network = super::Network {
            client: self.clone(),
            state,
            store,
            key,
            node,
        };
        network.reconnect().await.map_err(|e| {
            if matches!(e, super::NetworkError::Remote(_)) {
                Unavailable
            } else {
                Invalid
            }
        })?;
        Ok(outcome)
    }
}
