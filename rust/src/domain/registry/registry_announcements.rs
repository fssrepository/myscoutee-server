use super::{
    Network,
    NetworkError::{self, Input, Local, Protocol},
    registry_local_store::{valid_id, valid_token},
    registry_node_identity::{read_regular, regular},
    registry_operator_actions::{https, nullable},
    registry_operator_network::{ZERO, decode_cursor, text},
    registry_preflight::VERSION,
};
use myscoutee_base::{
    common::security::crypto::signatures::{
        PublicKey, canonical, sha256, standard_base64, utc_timestamp, valid_hash,
    },
    domain::platform::{
        MANIFEST_VERSION, OperatorAnnouncementDto, OperatorAnnouncementLinkDto,
        OperatorAnnouncementLocalizationDto, OperatorAnnouncementPageDto,
        OperatorAnnouncementSnapshotDto, OperatorUpdateManifestDto, UpdateManifest, parse_version,
        signing_key_id, valid_announcement_id, valid_signing_key_id,
    },
};
use serde::Deserialize;
use tokio::task::spawn_blocking;

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AnnouncementQuery {
    kind: String,
    severity: String,
    channel: String,
    include_expired: bool,
    limit: Option<i32>,
    cursor: String,
}
#[derive(Deserialize)]
struct Entry {
    protocol_version: String,
    registry_scope: String,
    sequence: i64,
    announcement_id: String,
    publication_id: String,
    kind: String,
    severity: String,
    published_at: String,
    #[serde(default, deserialize_with = "nullable")]
    expires_at: String,
    #[serde(default, deserialize_with = "nullable")]
    title_key: String,
    #[serde(default, deserialize_with = "nullable")]
    body_key: String,
    localizations: Option<Vec<OperatorAnnouncementLocalizationDto>>,
    links: Option<Vec<OperatorAnnouncementLinkDto>>,
    update_manifest: Option<UpdateManifest>,
    content_hash: String,
    links_hash: String,
    update_manifest_hash: String,
    previous_announcement_hash: String,
    announcement_hash: String,
    accepted_at: String,
    registry_key_id: String,
    signature: String,
}
#[derive(Deserialize)]
struct Snapshot {
    snapshot_id: String,
    as_of: String,
    through_sequence: i64,
    announcement_head_hash: String,
    #[serde(default, deserialize_with = "nullable")]
    kind: String,
    #[serde(default, deserialize_with = "nullable")]
    severity: String,
    #[serde(default, deserialize_with = "nullable")]
    channel: String,
    include_expired: bool,
    created_at: String,
    snapshot_hash: String,
    registry_scope: String,
    registry_key_id: String,
    signature: String,
}
#[derive(Deserialize)]
struct Cursor {
    version: u8,
    after_sequence: i64,
    snapshot_id: String,
    as_of: String,
    through_sequence: i64,
    announcement_head_hash: String,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    severity: String,
    #[serde(default)]
    channel: String,
    #[serde(default)]
    include_expired: bool,
    created_at: String,
}
#[derive(Deserialize)]
struct Page {
    snapshot: Snapshot,
    items: Vec<Entry>,
    next_cursor: Option<String>,
}
fn kind(s: &str) -> bool {
    matches!(s, "GENERAL" | "UPDATE" | "MAINTENANCE" | "SECURITY")
}
fn severity(s: &str) -> bool {
    matches!(s, "INFO" | "NOTICE" | "WARNING" | "CRITICAL")
}
fn channel(s: &str) -> bool {
    (1..=32).contains(&s.len())
        && s.bytes().enumerate().all(|(i, b)| {
            b.is_ascii_lowercase() || i > 0 && (b.is_ascii_digit() || b"._-".contains(&b))
        })
}
impl Cursor {
    fn matches(&self, s: &Snapshot) -> bool {
        self.snapshot_id == s.snapshot_id
            && self.as_of == s.as_of
            && self.through_sequence == s.through_sequence
            && self.announcement_head_hash == s.announcement_head_hash
            && self.created_at == s.created_at
    }
}

fn manifest(
    m: UpdateManifest,
    published: &str,
    key: Option<&PublicKey>,
) -> Result<(OperatorUpdateManifestDto, String), NetworkError> {
    let release = parse_version(&m.release_version)?;
    let size = m.artifact_size_bytes.ok_or(Protocol)?;
    let backup = m.backup_required.ok_or(Protocol)?;
    let downtime = m.expected_downtime_seconds.ok_or(Protocol)?;
    if m.manifest_version != MANIFEST_VERSION
        || parse_version(&m.minimum_compatible_version)?
            > parse_version(&m.maximum_compatible_version)?
        || !channel(&m.channel)
        || m.published_at != published
        || !https(&m.artifact_url)
        || !reqwest::Url::parse(&m.artifact_url)
            .is_ok_and(|u| u.path().to_ascii_lowercase().ends_with(".deb"))
        || !(1..=17179869184).contains(&size)
        || !valid_hash(&m.artifact_sha256)
        || !valid_signing_key_id(&m.package_signing_key_id)
        || standard_base64(&m.package_signature)?.len() != 64
        || !https(&m.release_notes_url)
        || !(0..=86400).contains(&downtime)
    {
        return Err(Protocol);
    }
    let different = |s: &str| parse_version(s).is_ok_and(|v| v != release);
    match m.status.as_str() {
        "AVAILABLE"
            if m.superseded_by_version.is_empty()
                && m.revocation_reason.is_empty()
                && (m.supersedes_version.is_empty() || different(&m.supersedes_version)) =>
        {
            ()
        }
        "SUPERSEDED"
            if m.supersedes_version.is_empty()
                && m.revocation_reason.is_empty()
                && different(&m.superseded_by_version) =>
        {
            ()
        }
        "REVOKED"
            if m.supersedes_version.is_empty()
                && m.superseded_by_version.is_empty()
                && text(m.revocation_reason.trim())
                && m.revocation_reason.chars().count() <= 1000 =>
        {
            ()
        }
        _ => return Err(Protocol),
    }
    let hash = sha256(&m.canonical()?);
    let matching = key.filter(|k| signing_key_id(&k.to_der()) == m.package_signing_key_id);
    let verified = if let Some(k) = matching {
        k.verify_base64(&m.release_package()?, &m.package_signature)?
    } else {
        false
    };
    Ok((
        OperatorUpdateManifestDto {
            manifest_version: m.manifest_version,
            release_version: m.release_version,
            channel: m.channel,
            published_at: m.published_at,
            minimum_compatible_version: m.minimum_compatible_version,
            maximum_compatible_version: m.maximum_compatible_version,
            artifact_url: m.artifact_url,
            artifact_size_bytes: size,
            artifact_sha256: m.artifact_sha256,
            package_signing_key_id: m.package_signing_key_id,
            package_signature: m.package_signature,
            release_notes_url: m.release_notes_url,
            backup_required: backup,
            expected_downtime_seconds: downtime,
            status: m.status,
            supersedes_version: m.supersedes_version,
            superseded_by_version: m.superseded_by_version,
            revocation_reason: m.revocation_reason,
            package_signing_key_configured: key.is_some(),
            package_signing_key_matches: matching.is_some(),
            package_signature_verified: verified,
        },
        hash,
    ))
}

impl Network {
    fn announcement_cursor(
        &self,
        q: &AnnouncementQuery,
        raw: &str,
    ) -> Result<Option<Cursor>, NetworkError> {
        if raw.is_empty() {
            return Ok(None);
        }
        let (payload, sig) = decode_cursor(raw)?;
        let mut msg = b"myscoutee-registry-announcement-cursor-v1\n".to_vec();
        msg.extend_from_slice(&payload);
        if !self.key.verify(&msg, &sig) {
            return Err(Input);
        }
        let c: Cursor = serde_json::from_slice(&payload).map_err(|_| Input)?;
        if c.version != 1
            || c.kind != q.kind
            || c.severity != q.severity
            || c.channel != q.channel
            || c.include_expired != q.include_expired
            || c.after_sequence <= 0
            || c.after_sequence > c.through_sequence
            || !valid_id(&c.snapshot_id, "annsnap_")
            || utc_timestamp(&c.as_of).is_err()
            || !valid_hash(&c.announcement_head_hash)
            || utc_timestamp(&c.created_at).is_err()
        {
            return Err(Input);
        }
        Ok(Some(c))
    }
    fn announcement(
        &self,
        e: Entry,
        key: Option<&PublicKey>,
    ) -> Result<OperatorAnnouncementDto, NetworkError> {
        if e.protocol_version != VERSION
            || e.registry_scope != self.scope()
            || e.registry_key_id != self.key_id()
            || !valid_announcement_id(&e.announcement_id)
            || !valid_token(&e.publication_id)
            || !kind(&e.kind)
            || !severity(&e.severity)
            || utc_timestamp(&e.published_at).is_err()
            || !e.expires_at.is_empty() && utc_timestamp(&e.expires_at).is_err()
            || utc_timestamp(&e.accepted_at).is_err()
            || e.update_manifest.is_some() && e.kind != "UPDATE"
        {
            return Err(Protocol);
        }
        let localizations = e.localizations.unwrap_or_default();
        let links = e.links.unwrap_or_default();
        let mut content = canonical(
            true,
            &[
                "myscoutee-registry-announcement-content-v1",
                &e.title_key,
                &e.body_key,
                &localizations.len().to_string(),
            ],
        )?;
        for l in &localizations {
            content.extend(canonical(
                true,
                &[
                    &l.locale,
                    &sha256(l.title.as_bytes()),
                    &sha256(l.body.as_bytes()),
                ],
            )?)
        }
        let mut link_data = canonical(
            true,
            &[
                "myscoutee-registry-announcement-links-v1",
                &links.len().to_string(),
            ],
        )?;
        for l in &links {
            link_data.extend(canonical(true, &[&l.relation, &l.url])?)
        }
        let update_manifest = if let Some(m) = e.update_manifest {
            let (verified, hash) = manifest(m, &e.published_at, key)?;
            if hash != e.update_manifest_hash {
                return Err(Protocol);
            }
            Some(verified)
        } else {
            if e.update_manifest_hash != ZERO {
                return Err(Protocol);
            }
            None
        };
        let hash = sha256(&canonical(
            true,
            &[
                "myscoutee-registry-announcement-entry-v1",
                &e.protocol_version,
                &e.registry_scope,
                &e.sequence.to_string(),
                &e.announcement_id,
                &e.publication_id,
                &e.kind,
                &e.severity,
                &e.published_at,
                &e.expires_at,
                &e.content_hash,
                &e.links_hash,
                &e.update_manifest_hash,
                &e.previous_announcement_hash,
                &e.accepted_at,
                &e.registry_key_id,
            ],
        )?);
        let msg = canonical(
            false,
            &[
                "myscoutee-registry-announcement-receipt-v1",
                &hash,
                &e.registry_scope,
                &e.registry_key_id,
            ],
        )?;
        if sha256(&content) != e.content_hash
            || sha256(&link_data) != e.links_hash
            || !valid_hash(&e.previous_announcement_hash)
            || hash != e.announcement_hash
            || !self.key.verify_base64(&msg, &e.signature)?
        {
            return Err(Protocol);
        }
        Ok(OperatorAnnouncementDto {
            sequence: e.sequence,
            announcement_id: e.announcement_id,
            kind: e.kind,
            severity: e.severity,
            published_at: e.published_at,
            expires_at: (!e.expires_at.is_empty()).then_some(e.expires_at),
            title_key: (!e.title_key.is_empty()).then_some(e.title_key),
            body_key: (!e.body_key.is_empty()).then_some(e.body_key),
            localizations,
            links,
            update_manifest,
            update_manifest_hash: e.update_manifest_hash,
            announcement_hash: hash,
        })
    }

    pub async fn announcements(
        &self,
        mut q: AnnouncementQuery,
    ) -> Result<OperatorAnnouncementPageDto, NetworkError> {
        for s in [&mut q.kind, &mut q.severity, &mut q.channel, &mut q.cursor] {
            if s.trim() != s {
                *s = s.trim().to_owned()
            }
        }
        if !q.kind.is_empty() && !kind(&q.kind)
            || !q.severity.is_empty() && !severity(&q.severity)
            || !q.channel.is_empty()
                && (!text(&q.channel) || !q.kind.is_empty() && q.kind != "UPDATE")
            || q.limit.is_some_and(|l| !(1..=100).contains(&l))
        {
            return Err(Input);
        }
        let before = self.announcement_cursor(&q, &q.cursor)?;
        let params = [
            ("kind", q.kind.as_str()),
            ("severity", &q.severity),
            ("channel", &q.channel),
            ("cursor", &q.cursor),
        ];
        let mut params: Vec<_> = params.into_iter().filter(|(_, s)| !s.is_empty()).collect();
        if q.include_expired {
            params.push(("include_expired", "true"))
        }
        let limit = q.limit.map(|l| l.to_string());
        if let Some(v) = limit.as_deref() {
            params.push(("limit", v))
        }
        let page: Page = self.client.query("/v1/announcements", &params).await?;
        let next_cursor = page.next_cursor.unwrap_or_default();
        let after = self
            .announcement_cursor(&q, &next_cursor)
            .map_err(|_| Protocol)?;
        let s = page.snapshot;
        if !valid_id(&s.snapshot_id, "annsnap_")
            || utc_timestamp(&s.as_of).is_err()
            || s.through_sequence < 0
            || !valid_hash(&s.announcement_head_hash)
            || utc_timestamp(&s.created_at).is_err()
            || s.kind != q.kind
            || s.severity != q.severity
            || s.channel != q.channel
            || s.include_expired != q.include_expired
            || s.registry_scope != self.scope()
            || s.registry_key_id != self.key_id()
            || before.is_some_and(|c| !c.matches(&s))
            || after.is_some_and(|c| !c.matches(&s))
        {
            return Err(Protocol);
        }
        let hash = sha256(&canonical(
            true,
            &[
                "myscoutee-registry-announcement-snapshot-hash-v1",
                &s.snapshot_id,
                &s.as_of,
                &s.through_sequence.to_string(),
                &s.announcement_head_hash,
                &s.kind,
                &s.severity,
                &s.channel,
                &s.include_expired.to_string(),
                &s.created_at,
                &s.registry_scope,
                &s.registry_key_id,
            ],
        )?);
        let msg = canonical(
            false,
            &[
                "myscoutee-registry-announcement-snapshot-receipt-v1",
                &hash,
                &s.registry_scope,
                &s.registry_key_id,
            ],
        )?;
        if hash != s.snapshot_hash || !self.key.verify_base64(&msg, &s.signature)? {
            return Err(Protocol);
        }
        let file = self.client.config.package_key.clone();
        let key = spawn_blocking(move || {
            if !regular(&file).map_err(|_| Local)? {
                return Ok(None);
            }
            let key = PublicKey::parse(&read_regular(&file, 4096).map_err(|_| Local)?)
                .map_err(|_| Local)?;
            Ok::<_, NetworkError>(Some(key))
        })
        .await
        .map_err(|_| Local)??;
        let mut previous = i64::MAX;
        let mut items = Vec::with_capacity(page.items.len());
        for e in page.items {
            if e.sequence <= 0 || e.sequence > s.through_sequence || e.sequence >= previous {
                return Err(Protocol);
            }
            previous = e.sequence;
            items.push(self.announcement(e, key.as_ref())?);
        }
        Ok(OperatorAnnouncementPageDto {
            snapshot: Some(OperatorAnnouncementSnapshotDto {
                snapshot_id: s.snapshot_id,
                as_of: s.as_of,
                through_sequence: s.through_sequence,
                announcement_head_hash: s.announcement_head_hash,
                kind: s.kind,
                severity: s.severity,
                channel: s.channel,
                include_expired: s.include_expired,
                created_at: s.created_at,
                snapshot_hash: s.snapshot_hash,
            }),
            items,
            next_cursor,
        })
    }
}
