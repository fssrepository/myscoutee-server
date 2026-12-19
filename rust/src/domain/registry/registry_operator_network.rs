use super::{
    Client, HTTPError, Registry, Signer,
    registry_local_store::{LocalState, LocalStore},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use myscoutee_base::common::{
    bootstrap::Error,
    security::crypto::signatures::{PublicKey, valid_hash},
};
use tokio::task::spawn_blocking;

#[derive(Debug)]
pub enum NetworkError {
    Input,
    Local,
    Protocol,
    Remote(HTTPError),
}
impl From<Error> for NetworkError {
    fn from(e: Error) -> Self {
        match e.downcast::<HTTPError>() {
            Ok(err) => Self::Remote(*err),
            Err(_) => Self::Protocol,
        }
    }
}

pub struct Network {
    pub(super) client: Client,
    pub(super) state: LocalState,
    pub(super) node: Signer,
    pub(super) key: PublicKey,
    pub(super) store: LocalStore,
}
impl Network {
    pub async fn open(c: Registry, deployment: String) -> Result<Self, NetworkError> {
        use NetworkError::Local;
        if !valid_hash(&c.expected_fingerprint) {
            return Err(Local);
        }
        spawn_blocking(move || {
            let node = Signer::load(&c).map_err(|_| Local)?;
            let store = LocalStore::open(&c.state_dir).map_err(|_| Local)?;
            let state = store.load(&c, &node, false).map_err(|_| Local)?;
            let registration = state.registration.as_ref().ok_or(Local)?;
            if registration.receipt.deployment_id != deployment
                || state.trusted_registry_key_fingerprint.as_ref() != Some(&c.expected_fingerprint)
            {
                return Err(Local);
            }
            let (key, _) = state
                .verify_registration(&c, &registration.receipt)
                .map_err(|_| Local)?;
            let client = Client::new(c).map_err(|_| Local)?;
            Ok(Self {
                client,
                state,
                node,
                key,
                store,
            })
        })
        .await
        .map_err(|_| Local)?
    }
    pub(super) fn key_id(&self) -> &str {
        &self
            .state
            .registration
            .as_ref()
            .unwrap()
            .receipt
            .registry_key_id
    }
    pub fn deployment_id(&self) -> &str {
        self.state.deployment_id.as_deref().unwrap()
    }
}
pub(super) fn rational(num: &str, den: &str) -> bool {
    let number = |s: &str| {
        !s.is_empty()
            && (s.len() == 1 || !s.starts_with('0'))
            && s.bytes().all(|b| b.is_ascii_digit())
    };
    number(num) && number(den) && den != "0"
}
pub(super) fn text(s: &str) -> bool {
    !s.is_empty() && !s.contains(['\r', '\n'])
}
pub(super) fn decode_cursor(s: &str) -> Result<(Vec<u8>, Vec<u8>), NetworkError> {
    use NetworkError::Input;
    if s.len() > 4096 {
        return Err(Input);
    }
    let (a, b) = s.split_once('.').ok_or(Input)?;
    let payload = URL_SAFE_NO_PAD.decode(a).map_err(|_| Input)?;
    let sig = URL_SAFE_NO_PAD.decode(b).map_err(|_| Input)?;
    if payload.is_empty() || sig.len() != 64 {
        return Err(Input);
    }
    Ok((payload, sig))
}
pub(super) const ZERO: &str =
    "sha256:0000000000000000000000000000000000000000000000000000000000000000";
pub(super) fn head(i: i64, hash: &str) -> bool {
    i >= 0 && valid_hash(hash) && (i == 0) == (hash == ZERO)
}
