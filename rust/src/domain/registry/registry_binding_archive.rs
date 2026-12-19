use super::{
    Action, Network,
    NetworkError::{self, Local},
    registry_action_journal::Entry,
    registry_local_store::{read, valid_id, write},
    registry_node_identity::{directory, prepare_parent, read_regular, regular, write_atomic},
    registry_operator_actions::ActionReceipt,
    registry_operator_network::text,
};
use myscoutee_base::common::{bootstrap::Error, security::crypto::signatures::utc_timestamp};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, Permissions},
    io::ErrorKind,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};
use tokio::task::spawn_blocking;
use uuid::Uuid;

#[derive(Serialize, Deserialize, PartialEq, Eq)]
struct Manifest {
    schema_version: i32,
    archive_id: String,
    registry_base_url: String,
    registry_scope: String,
    registry_key_id: String,
    registry_public_key_fingerprint: String,
    deployment_id: String,
    deactivation_audit_index: i64,
    deactivation_audit_hash: String,
    deactivated_at: String,
    archived_at: String,
    archived_by: String,
}
pub struct BindingArchive {
    active: PathBuf,
    archive: PathBuf,
}

fn manifest(path: &Path) -> Result<Manifest, Error> {
    directory(path)?;
    let m: Manifest =
        read(&path.join("archive-manifest.json"))?.ok_or("missing archive manifest")?;
    if m.schema_version != 1
        || !valid_id(&m.archive_id, "opa_")
        || path.file_name().and_then(|v| v.to_str())
            != Some(format!("binding-{}", m.archive_id).as_str())
    {
        return Err("invalid archive manifest".into());
    }
    Ok(m)
}

fn files(dir: &Path) -> Result<Vec<PathBuf>, Error> {
    let receipts = dir.join("receipts");
    directory(&receipts)?;
    let mut files = Vec::new();
    for f in fs::read_dir(receipts)? {
        let f = f?;
        if !f.file_type()?.is_file() {
            return Err("invalid registry receipt file".into());
        }
        files.push(Path::new("receipts").join(f.file_name()));
    }
    files.push("deployment-state.json".into());
    Ok(files)
}
fn sync(dir: &Path) -> Result<(), Error> {
    directory(&dir.join("receipts"))?.sync_all()?;
    directory(dir)?.sync_all()?;
    Ok(())
}
impl BindingArchive {
    fn restore_files(&self) -> Result<(), Error> {
        manifest(&self.archive)?;
        for name in files(&self.archive)? {
            let data = read_regular(&self.archive.join(&name), 1048576)?;
            let file = self.active.join(&name);
            if regular(&file)? {
                if read_regular(&file, 1048576)? != data {
                    return Err("different active binding".into());
                }
            } else {
                write_atomic(&file, &data, 0o600, false)?
            }
        }
        sync(&self.active)
    }
    pub async fn restore(self) -> Result<(), NetworkError> {
        spawn_blocking(move || self.restore_files())
            .await
            .map_err(|_| Local)?
            .map_err(|_| Local)
    }
    fn publish(&self, m: Manifest, paths: &[PathBuf]) -> Result<(), Error> {
        if self.archive.try_exists()? {
            let mut old = manifest(&self.archive)?;
            old.archived_at.clone_from(&m.archived_at);
            old.archived_by.clone_from(&m.archived_by);
            if old != m {
                return Err("conflicting binding archive".into());
            }
            return Ok(());
        }
        let root = self.archive.parent().ok_or("missing archive root")?;
        let stage = root.join(format!(".binding-{}", Uuid::new_v4()));
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(&stage)?;
        let result = (|| -> Result<(), Error> {
            fs::DirBuilder::new()
                .mode(0o700)
                .create(stage.join("receipts"))?;
            for name in paths {
                write_atomic(
                    &stage.join(name),
                    &read_regular(&self.active.join(name), 1048576)?,
                    0o600,
                    false,
                )?;
            }
            write(&stage.join("archive-manifest.json"), &m, false)?;
            sync(&stage)?;
            fs::rename(&stage, &self.archive)?;
            directory(root)?.sync_all()?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_dir_all(&stage);
        }
        result
    }

    fn archive(&self, m: Manifest) -> Result<(), Error> {
        let paths = files(&self.active)?;
        self.publish(m, &paths)?;
        directory(&self.archive.join("receipts"))?;
        for name in &paths {
            if read_regular(&self.active.join(name), 1048576)?
                != read_regular(&self.archive.join(name), 1048576)?
            {
                return Err("archived state mismatch".into());
            }
        }
        let result = (|| -> Result<(), Error> {
            for name in &paths {
                fs::remove_file(self.active.join(name))?
            }
            sync(&self.active)
        })();
        if result.is_err() {
            self.restore_files()?
        }
        result
    }
}

impl Network {
    pub(super) async fn reconnect(&self) -> Result<(), NetworkError> {
        let root = self.store.0.join("archives");
        let deployment = self.deployment_id().to_owned();
        let scope = self.scope().to_owned();
        let fingerprint = self.client.config.expected_fingerprint.clone();
        let found = spawn_blocking(move || -> Result<bool, Error> {
            match directory(&root) {
                Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
                result => {
                    result?;
                }
            }
            for entry in fs::read_dir(root)? {
                let entry = entry?;
                if !entry.file_name().to_string_lossy().starts_with("binding-") {
                    continue;
                }
                let m = manifest(&entry.path())?;
                if m.deployment_id == deployment
                    && m.registry_scope == scope
                    && m.registry_public_key_fingerprint == fingerprint
                {
                    return Ok(true);
                }
            }
            Ok(false)
        })
        .await
        .map_err(|_| Local)?
        .map_err(|_| Local)?;
        if found
            && !self.journal().await?.iter().any(|e| {
                matches!(
                    e.action(),
                    "deactivate-deployment" | "reactivate-deployment"
                )
            })
        {
            self.apply(Action {
                action: "reactivate-deployment".into(),
                ..Default::default()
            })
            .await?;
        }
        Ok(())
    }
    pub async fn archive(
        self,
        r: ActionReceipt,
        at: String,
        actor: String,
    ) -> Result<BindingArchive, NetworkError> {
        if r.action != "deactivate-deployment"
            || r.deployment_id != self.deployment_id()
            || r.subject_deployment_id != self.deployment_id()
            || r.registry_scope != self.scope()
            || r.registry_key_id != self.key_id()
            || !valid_id(&r.action_id, "opa_")
            || !text(&actor)
            || actor.chars().count() > 512
            || self.client.config.base_url.len() > 2048
            || utc_timestamp(&at).is_err()
        {
            return Err(Local);
        }
        spawn_blocking(move || -> Result<BindingArchive, Error> {
            let dir = &self.store.0;
            let e: Entry = read(
                &dir.join("receipts")
                    .join(format!("operator-action-{}.json", r.action_id)),
            )?
            .ok_or("missing deactivation receipt")?;
            if e.receipt != r || self.verify_entry(&e).is_err() {
                return Err("invalid deactivation receipt".into());
            }
            let root = dir.join("archives");
            prepare_parent(&root)?;
            directory(&root)?.set_permissions(Permissions::from_mode(0o700))?;
            let archive = BindingArchive {
                active: dir.clone(),
                archive: root.join(format!("binding-{}", r.action_id)),
            };
            archive.archive(Manifest {
                schema_version: 1,
                archive_id: r.action_id,
                registry_base_url: self.client.config.base_url,
                registry_scope: r.registry_scope,
                registry_key_id: r.registry_key_id,
                registry_public_key_fingerprint: self.client.config.expected_fingerprint,
                deployment_id: r.deployment_id,
                deactivation_audit_index: r.audit_index,
                deactivation_audit_hash: r.audit_hash,
                deactivated_at: r.accepted_at,
                archived_at: at,
                archived_by: actor,
            })?;
            Ok(archive)
        })
        .await
        .map_err(|_| Local)?
        .map_err(|_| Local)
    }
}
