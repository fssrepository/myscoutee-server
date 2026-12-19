use super::Client;
use myscoutee_base::common::{
    bootstrap::Error,
    security::crypto::signatures::{PublicKey, canonical, sha256, standard_base64},
};
use serde::Deserialize;

pub const IDENTITY_PATH: &str = "/v1/registry/identity";
pub const VERSION: &str = "1";
#[derive(Deserialize)]
pub(super) struct Identity {
    protocol_version: String,
    registry_scope: String,
    registry_key_id: String,
    registry_public_key: String,
    signature: String,
}

pub struct Inspection {
    pub endpoint: String,
    pub version: String,
    pub scope: String,
    pub key_id: String,
    pub fingerprint: String,
    pub public_key: String,
}
pub fn valid_scope(s: &str) -> bool {
    (3..=128).contains(&s.len())
        && s.bytes().enumerate().all(|(i, b)| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || i > 0 && b".:_-".contains(&b)
        })
}
pub(super) fn registry_key_id(fingerprint: &str) -> String {
    format!("rkey_{}", &fingerprint[7..39])
}

impl Identity {
    pub(super) fn verify(
        self,
        base: &str,
        scope: &str,
        fingerprint: &str,
    ) -> Result<Inspection, Error> {
        let v = self;
        if v.protocol_version != VERSION
            || !valid_scope(&v.registry_scope)
            || !scope.is_empty() && v.registry_scope != scope
        {
            return Err("unexpected registry protocol or scope".into());
        }
        let der = standard_base64(&v.registry_public_key)?;
        let key = PublicKey::parse(&der)?;
        let actual = sha256(&der);
        if key.to_der() != der
            || v.registry_key_id != registry_key_id(&actual)
            || !fingerprint.is_empty() && fingerprint != actual
        {
            return Err("unexpected registry key".into());
        }
        let msg = canonical(
            false,
            &[
                "myscoutee-registry-identity-v1",
                &v.protocol_version,
                &v.registry_scope,
                &v.registry_key_id,
                &v.registry_public_key,
            ],
        )?;
        if !key.verify_base64(&msg, &v.signature)? {
            return Err("invalid registry identity signature".into());
        }
        Ok(Inspection {
            endpoint: format!("{base}{IDENTITY_PATH}"),
            version: v.protocol_version,
            scope: v.registry_scope,
            key_id: v.registry_key_id,
            fingerprint: actual,
            public_key: v.registry_public_key,
        })
    }
}
impl Client {
    pub async fn inspect(&self) -> Result<Inspection, Error> {
        self.get::<Identity>(IDENTITY_PATH).await?.verify(
            &self.config.base_url,
            &self.config.scope,
            &self.config.expected_fingerprint,
        )
    }
}
