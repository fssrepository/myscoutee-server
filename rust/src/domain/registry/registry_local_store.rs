use super::{
    Registry, Signer,
    registry_node_identity::{directory, prepare_parent, read_regular, regular, write_atomic},
    registry_preflight::VERSION,
    valid_scope,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use myscoutee_base::common::{
    bootstrap::Error,
    iso,
    security::crypto::signatures::{canonical, utc_timestamp, valid_hash},
};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    fs::Permissions,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};
use time::OffsetDateTime;
const LIMIT: usize = 1048576;

#[derive(Debug, Clone, Copy)]
pub enum EnrollmentFailure {
    Invalid,
    Missing,
    Node,
    Trust,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct RegistrationResponse {
    pub protocol_version: String,
    pub registry_scope: String,
    pub deployment_id: String,
    pub registered_at: String,
    pub public_key_fingerprint: String,
    pub registry_key_id: String,
    pub registry_public_key: String,
    pub receipt_signature: String,
    pub duplicate: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct MAUReceipt {
    pub ledger_index: i64,
    pub entry_hash: String,
    pub previous_entry_hash: String,
    pub batch_hash: String,
    pub kind: String,
    pub period: String,
    pub ruleset_version: String,
    pub qualified_mau_count: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commitment_hash: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub supersedes_batch_id: Option<String>,
    pub accepted_at: String,
    pub checkpoint_date: String,
    pub registry_scope: String,
    pub registry_key_id: String,
    pub registry_public_key: String,
    pub signature: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct BatchResponse {
    pub protocol_version: String,
    pub registry_scope: String,
    pub batch_id: String,
    pub deployment_id: String,
    pub idempotency_key: String,
    pub duplicate: bool,
    pub receipt: MAUReceipt,
}

#[derive(Serialize, Deserialize)]
pub(super) struct RegistrationState {
    pub receipt: RegistrationResponse,
}
#[derive(Serialize, Deserialize)]
pub(super) struct LocalState {
    pub schema_version: u32,
    pub protocol_version: String,
    pub registry_scope: String,
    pub public_key_fingerprint: String,
    pub registration_idempotency_key: String,
    pub registration_software_version: String,
    pub installation_idempotency_key: String,
    pub installation_period: String,
    pub trusted_registry_key_fingerprint: Option<String>,
    pub deployment_id: Option<String>,
    pub registration: Option<RegistrationState>,
    pub installation_batch: Option<BatchResponse>,
    pub updated_at: String,
}
pub(crate) fn token(prefix: &str) -> Result<String, Error> {
    let mut buf = [0; 24];
    SystemRandom::new()
        .fill(&mut buf)
        .map_err(|_| "registry random source unavailable")?;
    Ok(format!("{prefix}{}", URL_SAFE_NO_PAD.encode(buf)))
}
pub(crate) fn valid_id(s: &str, prefix: &str) -> bool {
    s.strip_prefix(prefix).is_some_and(|x| {
        x.len() == 32
            && x.bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    })
}
pub(crate) fn period(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 7
        && b[..4].iter().all(u8::is_ascii_digit)
        && b[4] == b'-'
        && matches!(&b[5..], [b'0', b'1'..=b'9'] | [b'1', b'0'..=b'2'])
}
pub(crate) fn valid_token(s: &str) -> bool {
    (8..=128).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_graphic())
}
impl LocalState {
    fn validate(&self) -> Result<(), Error> {
        let s = self;
        canonical(false, &[&s.registration_software_version])?;
        utc_timestamp(&s.updated_at)?;
        if s.schema_version != 1
            || s.protocol_version != VERSION
            || !valid_scope(&s.registry_scope)
            || !valid_hash(&s.public_key_fingerprint)
            || !valid_token(&s.registration_idempotency_key)
            || !valid_token(&s.installation_idempotency_key)
            || !period(&s.installation_period)
            || s.registration_software_version.chars().count() > 128
            || s.trusted_registry_key_fingerprint
                .as_ref()
                .is_some_and(|v| !valid_hash(v))
            || s.deployment_id
                .as_ref()
                .is_some_and(|v| !valid_id(v, "dep_"))
            || s.registration.as_ref().is_some_and(|r| {
                s.deployment_id.as_ref() != Some(&r.receipt.deployment_id)
                    || s.registry_scope != r.receipt.registry_scope
            })
            || s.installation_batch.as_ref().is_some_and(|b| {
                s.registration.is_none()
                    || b.registry_scope != s.registry_scope
                    || b.receipt.registry_scope != s.registry_scope
            })
        {
            return Err("invalid registry state".into());
        }
        Ok(())
    }
}
pub(super) fn read<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, Error> {
    if !regular(path)? {
        return Ok(None);
    }
    Ok(Some(serde_json::from_slice(&read_regular(
        path,
        LIMIT as u64,
    )?)?))
}
pub(super) fn write(path: &Path, v: &impl Serialize, replace: bool) -> Result<(), Error> {
    regular(path)?;
    let data = serde_json::to_vec(v)?;
    if data.len() > LIMIT {
        return Err("registry state too large".into());
    }
    write_atomic(path, &data, 0o600, replace)
}
pub(super) struct LocalStore(pub PathBuf);
impl LocalStore {
    pub fn open(dir: &Path) -> Result<Self, Error> {
        if dir.file_name().is_none() {
            return Err("invalid state directory".into());
        }
        for path in [dir, &dir.join("receipts")] {
            prepare_parent(path)?;
            directory(path)?.set_permissions(Permissions::from_mode(0o700))?;
        }
        Ok(Self(dir.to_owned()))
    }
    pub fn save(&self, s: &mut LocalState, replace: bool) -> Result<(), Error> {
        s.updated_at = iso(OffsetDateTime::now_utc());
        s.validate()?;
        write(&self.0.join("deployment-state.json"), s, replace)
    }
    pub fn load(
        &self,
        c: &Registry,
        node: &Signer,
        create: bool,
    ) -> Result<LocalState, EnrollmentFailure> {
        use EnrollmentFailure::*;
        if let Some(s) =
            read::<LocalState>(&self.0.join("deployment-state.json")).map_err(|_| Invalid)?
        {
            s.validate().map_err(|_| Invalid)?;
            if s.registry_scope != c.scope {
                return Err(Invalid);
            }
            if s.public_key_fingerprint != node.fingerprint {
                return Err(Node);
            }
            return Ok(s);
        }
        if !create {
            return Err(Missing);
        }
        // Save both idempotency keys before the first POST.
        let mut state = LocalState {
            schema_version: 1,
            protocol_version: VERSION.into(),
            registry_scope: c.scope.clone(),
            public_key_fingerprint: node.fingerprint.clone(),
            registration_idempotency_key: token("registration_").map_err(|_| Invalid)?,
            registration_software_version: c.software_version.clone(),
            installation_idempotency_key: token("installation_").map_err(|_| Invalid)?,
            installation_period: iso(OffsetDateTime::now_utc())[..7].to_owned(),
            trusted_registry_key_fingerprint: None,
            deployment_id: None,
            registration: None,
            installation_batch: None,
            updated_at: String::new(),
        };
        self.save(&mut state, false).map_err(|_| Invalid)?;
        Ok(state)
    }
    pub fn installation(&self, b: &BatchResponse, existing: bool) -> Result<(), Error> {
        if !valid_id(&b.batch_id, "batch_") {
            return Err("invalid batch id".into());
        }
        let file = self
            .0
            .join("receipts")
            .join(format!("installation-test-{}.json", b.batch_id));
        if existing && let Some(saved) = read::<BatchResponse>(&file)? {
            if &saved != b {
                return Err("inconsistent receipt".into());
            }
            return Ok(());
        }
        write(&file, b, true)
    }
}
