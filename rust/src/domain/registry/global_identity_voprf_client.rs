use super::{
    Network, registry_enrollment::digest, registry_local_store::token, registry_preflight::VERSION,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use myscoutee_base::common::{
    bootstrap::Error,
    security::crypto::signatures::{canonical, sha256, standard_base64, utc_timestamp},
};
use p256::NistP256;
use serde::Deserialize;
use serde_json::json;
use unicode_normalization::UnicodeNormalization;
use voprf::{EvaluationElement, Group, Proof, VoprfClient};
use zeroize::Zeroizing;

const PATH: &str = "/v1/global-identities/evaluate";
pub const SUITE: &str = "P256-SHA256";
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(crate) struct IdentityKey {
    pub protocol_version: String,
    pub registry_scope: String,
    pub key_version: i64,
    pub suite: String,
    pub mode: String,
    pub public_key: String,
    pub status: String,
    pub activated_at: String,
    pub registry_key_id: String,
    pub registry_public_key: String,
    pub signature: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(crate) struct Evaluation {
    pub protocol_version: String,
    pub registry_scope: String,
    pub deployment_id: String,
    pub key_version: i64,
    pub suite: String,
    pub public_key: String,
    pub evaluated_element: String,
    pub proof: String,
    pub request_hash: String,
    pub response_hash: String,
    pub evaluated_at: String,
    pub registry_key_id: String,
    pub registry_public_key: String,
    pub receipt_signature: String,
    pub duplicate: bool,
}

pub(crate) fn normalize_email(email: &str) -> Result<Zeroizing<String>, Error> {
    let s = Zeroizing::new(email.nfc().collect::<String>().trim().to_lowercase());
    if s.find('@').is_none_or(|p| p == 0)
        || s.ends_with('@')
        || s.contains(['\n', '\r'])
        || s.encode_utf16().count() > 320
    {
        return Err("identity source".into());
    }
    Ok(s)
}
impl Network {
    pub(crate) async fn current_identity_key(&self) -> Result<IdentityKey, Error> {
        let key: IdentityKey = self
            .client
            .get("/v1/global-identities/voprf-keys/current")
            .await?;
        if key.protocol_version != VERSION
            || key.registry_scope != self.scope()
            || key.key_version <= 0
            || key.suite != SUITE
            || key.mode != "VOPRF"
            || key.status != "ACTIVE"
            || key.registry_key_id != self.key_id()
            || key.registry_public_key
                != self
                    .state
                    .registration
                    .as_ref()
                    .unwrap()
                    .receipt
                    .registry_public_key
        {
            return Err("identity key".into());
        }
        utc_timestamp(&key.activated_at)?;
        let msg = canonical(
            false,
            &[
                "myscoutee-registry-global-identity-voprf-key-v1",
                VERSION,
                self.scope(),
                &key.key_version.to_string(),
                SUITE,
                &key.mode,
                &key.public_key,
                &key.status,
                &key.activated_at,
                self.key_id(),
            ],
        )?;
        if !self.key.verify_base64(&msg, &key.signature)?
            || standard_base64(&key.public_key)?.len() != 33
        {
            return Err("identity key signature".into());
        }
        Ok(key)
    }

    pub(crate) async fn evaluate_identity(
        &self,
        key: &IdentityKey,
        normalized_email: &str,
    ) -> Result<String, Error> {
        let input = Zeroizing::new(canonical(
            false,
            &["myscoutee-global-identity-email-v1", normalized_email],
        )?);
        let public = NistP256::deserialize_elem(&standard_base64(&key.public_key)?)
            .map_err(|_| "identity key point")?;
        let blind = VoprfClient::<NistP256>::blind(&input, &mut rand_core::OsRng)
            .map_err(|_| "identity input")?;
        let blinded = STANDARD.encode(blind.message.serialize());
        let version = key.key_version.to_string();
        let payload = digest(&[
            "myscoutee-registry-global-identity-evaluate-payload-v1",
            &version,
            SUITE,
            &blinded,
        ])?;
        let id = token("gieval_")?;
        let body=self.node.request(PATH,self.scope(),self.deployment_id(),&id,&payload,json!({"deployment_id":self.deployment_id(),"key_version":key.key_version,"suite":SUITE,"blinded_element":blinded}))?;
        let expected = digest(&[
            "myscoutee-registry-request-v1",
            "POST",
            PATH,
            VERSION,
            self.scope(),
            self.deployment_id(),
            body["timestamp"].as_str().ok_or("timestamp")?,
            body["nonce"].as_str().ok_or("nonce")?,
            &id,
            &payload,
        ])?;
        let r: Evaluation = self.client.post(PATH, &body).await?;
        if r.protocol_version != VERSION
            || r.registry_scope != self.scope()
            || r.deployment_id != self.deployment_id()
            || r.key_version != key.key_version
            || r.suite != SUITE
            || r.public_key != key.public_key
            || r.request_hash != expected
            || r.registry_key_id != self.key_id()
            || r.registry_public_key != key.registry_public_key
        {
            return Err("identity evaluation".into());
        }
        utc_timestamp(&r.evaluated_at)?;
        let hash = digest(&[
            "myscoutee-registry-global-identity-evaluation-result-v1",
            &version,
            SUITE,
            &key.public_key,
            &r.evaluated_element,
            &r.proof,
        ])?;
        let signed = canonical(
            false,
            &[
                "myscoutee-registry-global-identity-evaluation-receipt-v1",
                VERSION,
                self.scope(),
                self.deployment_id(),
                &version,
                SUITE,
                &expected,
                &hash,
                &r.evaluated_at,
                self.key_id(),
            ],
        )?;
        if r.response_hash != hash || !self.key.verify_base64(&signed, &r.receipt_signature)? {
            return Err("identity evaluation signature".into());
        }
        let evaluated = standard_base64(&r.evaluated_element)?;
        let proof = standard_base64(&r.proof)?;
        if evaluated.len() != 33 || proof.len() != 64 {
            return Err("identity proof size".into());
        }
        let message = EvaluationElement::<NistP256>::deserialize(&evaluated)
            .map_err(|_| "evaluated point")?;
        let proof = Proof::<NistP256>::deserialize(&proof).map_err(|_| "identity proof")?;
        let output = Zeroizing::new(
            blind
                .state
                .finalize(&input, &message, &proof, public)
                .map_err(|_| "invalid identity proof")?,
        );
        let encoded = Zeroizing::new(STANDARD.encode(&*output));
        let commitment = Zeroizing::new(canonical(
            false,
            &[
                "myscoutee-network-identity-commitment-v1",
                &version,
                SUITE,
                &encoded,
            ],
        )?);
        Ok(sha256(&commitment))
    }
}
