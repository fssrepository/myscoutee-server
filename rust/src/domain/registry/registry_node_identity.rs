use super::Registry;
use base64::{Engine, engine::general_purpose::STANDARD};
use myscoutee_base::common::{
    bootstrap::Error,
    security::crypto::signatures::{PublicKey, sha256, standard_base64},
};
use ring::{
    rand::{SecureRandom, SystemRandom},
    signature::{Ed25519KeyPair, KeyPair},
};
use std::{
    fs::{self, DirBuilder, File, OpenOptions, Permissions},
    io::{ErrorKind, Read, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Component, Path},
};
use uuid::Uuid;
use zeroize::Zeroizing;

pub struct Signer {
    key: Ed25519KeyPair,
    pub public_key: String,
    pub fingerprint: String,
}

impl Signer {
    pub(super) fn verify(&self, data: &[u8], signature: &str) -> bool {
        let Ok(sig) = standard_base64(signature) else {
            return false;
        };
        ring::signature::UnparsedPublicKey::new(
            &ring::signature::ED25519,
            self.key.public_key().as_ref(),
        )
        .verify(data, &sig)
        .is_ok()
    }
    pub fn sign(&self, data: &[u8]) -> String {
        STANDARD.encode(self.key.sign(data).as_ref())
    }
    pub fn load(c: &Registry) -> Result<Self, Error> {
        let file = Zeroizing::new(read_regular(&c.private_key, 16384)?);
        let encoded = std::str::from_utf8(&file)?
            .trim()
            .strip_prefix("-----BEGIN PRIVATE KEY-----")
            .and_then(|v| v.strip_suffix("-----END PRIVATE KEY-----"))
            .ok_or("invalid deployment key PEM")?;
        let body = Zeroizing::new(encoded.split_ascii_whitespace().collect::<String>());
        let pkcs8 = Zeroizing::new(standard_base64(&body)?);
        let key = Ed25519KeyPair::from_pkcs8_maybe_unchecked(&pkcs8)
            .map_err(|_| "invalid deployment signing key")?;
        let der = read_regular(&c.public_key, 4096)?;
        let public = PublicKey::parse(&der)?;
        let check = b"myscoutee-registry-key-pair-check-v1\n";
        if der != public.to_der() || !public.verify(check, key.sign(check).as_ref()) {
            return Err("deployment keys do not match".into());
        }
        Ok(Self {
            key,
            public_key: STANDARD.encode(&der),
            fingerprint: sha256(&der),
        })
    }
}

fn open_regular(path: &Path) -> Result<File, Error> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err("expected regular registry file".into());
    }
    Ok(file)
}

pub(super) fn read_regular(path: &Path, max: u64) -> Result<Vec<u8>, Error> {
    let f = open_regular(path)?;
    let mut data = Vec::new();
    f.take(max + 1).read_to_end(&mut data)?;
    if data.is_empty() || data.len() as u64 > max {
        return Err("invalid registry file size".into());
    }
    Ok(data)
}

pub(super) fn regular(path: &Path) -> Result<bool, Error> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_file() => Ok(true),
        Ok(_) => Err("expected regular registry file".into()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

pub fn inspect_node(c: &Registry) -> (&'static str, Option<String>) {
    let (state, key) = observe_node(c);
    (state, key.map(|s| s.fingerprint))
}
pub fn observe_node(c: &Registry) -> (&'static str, Option<Signer>) {
    match (regular(&c.private_key), regular(&c.public_key)) {
        (Ok(false), Ok(false)) => ("MISSING", None),
        (Ok(true), Ok(true)) if let Ok(key) = Signer::load(c) => ("READY", Some(key)),
        _ => ("INCOMPLETE", None),
    }
}

pub(super) fn directory(path: &Path) -> std::io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path)
}

pub(super) fn prepare_parent(path: &Path) -> Result<(), Error> {
    let mut current = std::path::PathBuf::new();
    for component in path.components() {
        if component == Component::ParentDir {
            return Err("invalid registry directory".into());
        }
        current.push(component);
        if component == Component::RootDir {
            continue;
        }
        match fs::symlink_metadata(&current) {
            Ok(m) if m.is_dir() => continue,
            Ok(_) => return Err("unsafe registry directory".into()),
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        match DirBuilder::new().mode(0o700).create(&current) {
            Ok(()) => directory(
                current
                    .parent()
                    .ok_or("missing registry directory parent")?,
            )?
            .sync_all()?,
            Err(e)
                if e.kind() == ErrorKind::AlreadyExists
                    && fs::symlink_metadata(&current)?.is_dir() => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

pub(super) fn write_atomic(
    target: &Path,
    data: &[u8],
    mode: u32,
    replace: bool,
) -> Result<(), Error> {
    let parent = target.parent().ok_or("missing registry file parent")?;
    let dir = directory(parent)?;
    let stage = parent.join(format!(".registry-{}", Uuid::new_v4()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&stage)?;
    let result = (|| -> Result<(), Error> {
        file.set_permissions(Permissions::from_mode(mode))?;
        file.write_all(data)?;
        file.sync_all()?;
        if replace {
            fs::rename(&stage, target)?
        } else {
            fs::hard_link(&stage, target)?;
            fs::remove_file(&stage)?
        }
        dir.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(stage);
    }
    result
}

fn preserved(dir: &Path) -> Result<bool, Error> {
    match directory(dir) {
        Ok(_) => Ok(fs::read_dir(dir)?.next().transpose()?.is_some()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

// PKCS#8 v1 and SubjectPublicKeyInfo use the same fixed Ed25519 headers as Java and Go.
fn new_keys() -> Result<(Zeroizing<Vec<u8>>, Vec<u8>), Error> {
    let mut private = Zeroizing::new(vec![
        0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04,
        0x20,
    ]);
    private.resize(48, 0);
    SystemRandom::new()
        .fill(&mut private[16..])
        .map_err(|_| "registry key generation failed")?;
    let key = Ed25519KeyPair::from_pkcs8_maybe_unchecked(&private)
        .map_err(|_| "registry key generation failed")?;
    let mut public = vec![
        0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
    ];
    public.extend_from_slice(key.public_key().as_ref());
    let mut pem = Zeroizing::new(Vec::with_capacity(128));
    pem.extend_from_slice(b"-----BEGIN PRIVATE KEY-----\n");
    let encoded = Zeroizing::new(STANDARD.encode(&private[..]));
    pem.extend_from_slice(encoded.as_bytes());
    pem.extend_from_slice(b"\n-----END PRIVATE KEY-----\n");
    Ok((pem, public))
}

pub fn initialize_node(c: &Registry) -> Result<Signer, Error> {
    let private = std::path::absolute(&c.private_key)?;
    let public = std::path::absolute(&c.public_key)?;
    if private == public {
        return Err("invalid registry key paths".into());
    }
    for target in [&private, &public] {
        let parent = target.parent().ok_or("missing deployment key parent")?;
        prepare_parent(parent)?;
        if directory(parent)?.metadata()?.permissions().mode() & 0o077 != 0 {
            return Err("deployment key directory must be owner-only".into());
        }
    }
    let lock = directory(private.parent().unwrap())?;
    lock.lock()?;
    let (has_private, has_public, state) = (
        regular(&private)?,
        regular(&public)?,
        preserved(&c.state_dir)?,
    );
    if has_private && has_public {
        open_regular(&private)?.set_permissions(Permissions::from_mode(0o600))?;
        open_regular(&public)?.set_permissions(Permissions::from_mode(0o644))?;
        return Signer::load(c);
    }
    if state || has_private {
        return Err("cannot replace preserved registry identity".into());
    }
    // Only a public-only first attempt can be recovered without a saved binding.
    let parent = directory(public.parent().unwrap())?;
    if has_public {
        fs::remove_file(&public)?;
        parent.sync_all()?
    }
    let (pem, der) = new_keys()?;
    write_atomic(&public, &der, 0o644, false)?;
    if let Err(e) = write_atomic(&private, &pem, 0o600, false) {
        if matches!(regular(&private), Ok(false)) {
            fs::remove_file(&public)?;
            parent.sync_all()?
        }
        return Err(e);
    }
    Signer::load(c)
}
