use crate::domain::registry::{self, Client, Registry};
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    Database, IndexModel,
    bson::{Bson, Document, doc},
    error::{ErrorKind, WriteFailure},
    options::IndexOptions,
};
use myscoutee_base::{
    common::{iso, parse_exact_instant, security::crypto::signatures::sha256},
    domain::{chat::mapper::chat::text, integrations::service::integration_token::random_value},
};
use serde::Deserialize;
use serde_json::{Value, json};
use subtle::ConstantTimeEq;
use time::{Duration, OffsetDateTime};

const ID: &str = "deployment-registry";
const COLLECTION: &str = "operatorRegistrySettings";
const ENDPOINTS: &str = "operatorRegistryEndpoints";
const CONFLICT: StatusCode = StatusCode::CONFLICT;
const BAD: StatusCode = StatusCode::BAD_REQUEST;
const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;
const GATEWAY: StatusCode = StatusCode::BAD_GATEWAY;
type Response<T> = Result<T, StatusCode>;

pub struct OperatorRegistry<'a> {
    pub db: &'a Database,
    pub config: &'a Registry,
    pub actor: &'a str,
    pub labels: &'a myscoutee_base::domain::localization::Cache,
    pub accept: &'a str,
}
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RegistryRequest {
    base_url: Option<String>,
    expected_scope: Option<String>,
    inspection_token: Option<String>,
    registry_base_url: Option<String>,
    expected_registry_scope: Option<String>,
}

pub async fn ensure_indexes(db: &Database) -> mongodb::error::Result<()> {
    db.collection::<Document>(ENDPOINTS)
        .create_indexes([
            IndexModel::builder()
                .keys(doc! {"enabled":1,"sortOrder":1,"label":1,"_id":1})
                .options(
                    IndexOptions::builder()
                        .name("operator_registry_endpoint_enabled_sort".to_owned())
                        .build(),
                )
                .build(),
            IndexModel::builder()
                .keys(doc! {"baseUrl":1,"registryScope":1})
                .options(
                    IndexOptions::builder()
                        .name("operator_registry_endpoint_base_scope".to_owned())
                        .unique(true)
                        .build(),
                )
                .build(),
        ])
        .await?;
    super::operator_report_delivery::ensure_indexes(db).await
}
fn fields(d: &Document, keys: &[&str]) -> Value {
    let mut value = json!({});
    for k in keys {
        value[*k] = json!(d.get(*k));
    }
    value
}
fn registry_identity(d: &Document) -> Value {
    fields(d, &["identityEndpoint", "protocolVersion", "registryScope"])
}
fn same_registry(a: &Document, b: &Document) -> bool {
    [
        "baseUrl",
        "registryScope",
        "registryKeyId",
        "registryPublicKeyFingerprint",
    ]
    .iter()
    .all(|k| !text(a, k).is_empty() && a.get(k) == b.get(k))
}
fn compatible(row: &Document, next: &Document) -> bool {
    let Ok(selected) = row.get_document("selection") else {
        return true;
    };
    row.get_document("registrationRequest").is_err() && row.get_document("enrollment").is_err()
        || same_registry(selected, next)
}

impl OperatorRegistry<'_> {
    pub(super) async fn load(&self) -> Response<Document> {
        Ok(self
            .db
            .collection::<Document>(COLLECTION)
            .find_one(doc! {"_id":ID})
            .await
            .map_err(|_| STORAGE)?
            .unwrap_or_else(
                || doc! {"_id":ID,"schemaVersion":2,"lifecycle":"UNCONFIGURED","enabled":false},
            ))
    }
    async fn save(&self, row: &mut Document, now: OffsetDateTime) -> Response<()> {
        let stamp = iso(now);
        let mut audit = row.get_document("audit").cloned().unwrap_or_default();
        if text(&audit, "createdAt").is_empty() {
            audit.insert("createdAt", &stamp);
        }
        audit.insert("updatedAt", &stamp);
        audit.insert("updatedBy", self.actor);
        row.insert("schemaVersion", 2);
        row.insert("audit", audit);
        let c = self.db.collection::<Document>(COLLECTION);
        let error = |e: mongodb::error::Error| match e.kind.as_ref() {
            ErrorKind::Write(WriteFailure::WriteError(e)) if e.code == 11000 => CONFLICT,
            ErrorKind::Command(e) if e.code == 11000 => CONFLICT,
            _ => STORAGE,
        };
        match row.get("version") {
            None | Some(Bson::Null) => {
                row.insert("version", 0i64);
                c.insert_one(&*row).await.map_err(error)?;
            }
            Some(v) => {
                let prev = match v {
                    Bson::Int32(n) => i64::from(*n),
                    Bson::Int64(n) => *n,
                    _ => return Err(CONFLICT),
                };
                row.insert("version", prev.checked_add(1).ok_or(CONFLICT)?);
                if c.replace_one(doc! {"_id":ID,"version":prev}, &*row)
                    .await
                    .map_err(error)?
                    .matched_count
                    != 1
                {
                    return Err(CONFLICT);
                }
            }
        }
        Ok(())
    }

    pub(super) fn target(&self, url: &str, scope: &str) -> Response<(String, String)> {
        let mut url = url.trim();
        let mut scope = scope.trim();
        let c = self.config;
        if c.demo {
            if !c.base_url.is_empty() {
                let configured = registry::origin(&c.base_url).map_err(|_| BAD)?;
                if !url.is_empty() && registry::origin(url).map_err(|_| BAD)? != configured {
                    return Err(BAD);
                }
                url = &c.base_url;
            }
            if !c.scope.is_empty() {
                if !registry::valid_scope(&c.scope) {
                    return Err(STORAGE);
                }
                if !scope.is_empty() && scope != c.scope {
                    return Err(BAD);
                }
                scope = &c.scope
            }
        }
        let base = registry::origin(url).map_err(|_| BAD)?;
        if !c.demo && !base.to_ascii_lowercase().starts_with("https://")
            || !scope.is_empty() && !registry::valid_scope(scope)
        {
            return Err(BAD);
        }
        Ok((base, scope.into()))
    }
    pub(super) fn runtime(
        &self,
        base: &str,
        scope: &str,
        fingerprint: &str,
        confirmed: bool,
    ) -> Registry {
        let mut c = self.config.clone();
        c.enabled = true;
        c.confirmed = confirmed;
        c.trust_on_first_use = false;
        c.base_url = base.into();
        c.scope = scope.into();
        c.expected_fingerprint = fingerprint.into();
        if !c.demo {
            c.allow_http = false;
            c.http_hosts.clear()
        }
        c
    }
    async fn inspect_live(&self, base: &str, scope: &str, fingerprint: &str) -> Response<Document> {
        let client =
            Client::new(self.runtime(base, scope, fingerprint, false)).map_err(|_| GATEWAY)?;
        let v = client.inspect().await.map_err(|_| GATEWAY)?;
        Ok(
            doc! {"baseUrl":base,"registryScope":v.scope,"protocolVersion":v.version,"registryKeyId":v.key_id,"registryPublicKeyFingerprint":v.fingerprint,"identityEndpoint":v.endpoint},
        )
    }
    pub async fn inspect(&self, q: RegistryRequest) -> Response<Value> {
        let (base, scope) = self.target(
            q.base_url.as_deref().unwrap_or_default(),
            q.expected_scope.as_deref().unwrap_or_default(),
        )?;
        let mut draft = self.inspect_live(&base, &scope, "").await?;
        let mut row = self.load().await?;
        let now = OffsetDateTime::now_utc();
        let token = random_value("inspection_")?;
        let expires = iso(now + Duration::minutes(30));
        let response = json!({"inspectionToken":token,"expiresAt":expires,"baseUrl":base,"simulation":false,"registryIdentity":registry_identity(&draft)});
        draft.extend(doc!{"tokenHash":sha256(token.as_bytes()),"inspectedAt":iso(now),"inspectedBy":self.actor,"expiresAt":expires});
        row.insert("draftInspection", draft);
        if row.get_document("selection").is_err() {
            row.insert("lifecycle", "INSPECTED");
        }
        self.save(&mut row, now).await?;
        Ok(response)
    }
    fn select(&self, row: &mut Document, mut selection: Document, now: OffsetDateTime) {
        selection.insert("confirmedAt", iso(now));
        selection.insert("confirmedBy", self.actor);
        row.insert("selection", selection);
        row.insert("lifecycle", "CONFIGURED");
        row.insert("enabled", true);
        for field in ["draftInspection", "registrationRequest", "lastError"] {
            row.remove(field);
        }
    }
    pub async fn confirm(&self, q: RegistryRequest) -> Response<Value> {
        let mut row = self.load().await?;
        let d = row.get_document("draftInspection").map_err(|_| CONFLICT)?;
        let token = q.inspection_token.as_deref().unwrap_or_default().trim();
        if token.is_empty()
            || !bool::from(
                sha256(token.as_bytes())
                    .as_bytes()
                    .ct_eq(text(d, "tokenHash").as_bytes()),
            )
            || parse_exact_instant(text(d, "expiresAt"))
                .is_none_or(|t| t <= OffsetDateTime::now_utc())
        {
            return Err(CONFLICT);
        }
        let (base, scope) = self
            .target(text(d, "baseUrl"), text(d, "registryScope"))
            .map_err(|_| GATEWAY)?;
        let fresh = self
            .inspect_live(&base, &scope, text(d, "registryPublicKeyFingerprint"))
            .await?;
        if !same_registry(d, &fresh)
            || fresh.get("protocolVersion") != d.get("protocolVersion")
            || !compatible(&row, &fresh)
        {
            return Err(CONFLICT);
        }
        let now = OffsetDateTime::now_utc();
        self.select(&mut row, fresh, now);
        self.save(&mut row, now).await?;
        self.to_status(&row).await
    }

    pub async fn status(&self) -> Response<Value> {
        let row = self.load().await?;
        self.to_status(&row).await
    }
    async fn to_status(&self, row: &Document) -> Response<Value> {
        let mut records = self
            .db
            .collection::<Document>(ENDPOINTS)
            .find(doc! {"enabled":true})
            .sort(doc! {"sortOrder":1,"label":1,"_id":1})
            .await
            .map_err(|_| STORAGE)?;
        let mut list = Vec::new();
        let mut defaults = json!({"baseUrl":null,"registryScope":null});
        let selected = row.get_document("selection").ok();
        while let Some(e) = records.try_next().await.map_err(|_| STORAGE)? {
            if list.is_empty() {
                defaults = fields(&e, &["baseUrl", "registryScope"]);
            }
            let mut item = fields(&e, &["baseUrl", "label", "registryScope"]);
            item["id"] = json!(e.get("_id"));
            item["selected"] = json!(
                selected.is_some_and(|s| s.get("baseUrl") == e.get("baseUrl")
                    && s.get("registryScope") == e.get("registryScope"))
            );
            list.push(item);
        }
        let group =
            |name: &str, keys: &[&str]| row.get_document(name).ok().map(|d| fields(d, keys));
        let config = self.config.clone();
        let (state, _) = tokio::task::spawn_blocking(move || registry::inspect_node(&config))
            .await
            .map_err(|_| STORAGE)?;
        let audit = row.get_document("audit").cloned().unwrap_or_default();
        let mut problem = group("lastError", &["code", "message", "at", "retryable"]);
        if let Some(ref mut p) = problem
            && let Some(code) = p["code"].as_str()
            && let Some(value) = self
                .labels
                .snapshot()
                .request_message(self.accept, &error_label(code))
        {
            p["message"] = json!(value);
        }
        Ok(json!({
        "mode":if self.config.demo{"DEMO"}else{"REAL"},"lifecycle":row.get_str("lifecycle").unwrap_or("UNCONFIGURED"),
        "enabled":row.get_bool("enabled").unwrap_or(false),"simulation":false,"registryOptions":list,"candidateDefaults":defaults,
        "nodeIdentity":{"state":state,"initializedAt":row.get_document("nodeIdentity").ok().and_then(|d|d.get("initializedAt"))},
        "selection":selected.map(|s|json!({"baseUrl":s.get("baseUrl"),"confirmedAt":s.get("confirmedAt"),"registryIdentity":registry_identity(s)})),
        "draftInspection":group("draftInspection",&["baseUrl","registryScope","inspectedAt","expiresAt"]),
        "enrollment":group("enrollment",&["deploymentCode","installationTestBatchId","installationTestAcceptedAt","installationTestLedgerIndex","completedAt"]),
        "lastError":problem,
        "audit":fields(&audit,&["createdAt","updatedAt","lastAttemptAt","lastSuccessAt","disabledAt","updatedBy"])
        }))
    }
}

fn error_label(code: &str) -> String {
    format!(
        "operator.registry.error.{}",
        code.to_ascii_lowercase().replace('_', ".")
    )
}
impl OperatorRegistry<'_> {
    async fn fail(&self, row: &mut Document, code: &str) -> Response<Option<registry::Enrollment>> {
        let now = OffsetDateTime::now_utc();
        let message = self
            .labels
            .snapshot()
            .message("en", &error_label(code))
            .unwrap_or_default()
            .to_owned();
        row.insert("lastError",doc!{"code":code,"message":message,"at":iso(now),"retryable":code=="REGISTRY_UNAVAILABLE"});
        row.insert("lifecycle", "ERROR");
        self.save(row, now).await?;
        Ok(None)
    }
    async fn synchronize(&self, row: &mut Document) -> Response<Option<registry::Enrollment>> {
        use registry::EnrollmentFailure::*;
        let selected = row.get_document("selection").map_err(|_| CONFLICT)?;
        let c = self.runtime(
            text(selected, "baseUrl"),
            text(selected, "registryScope"),
            text(selected, "registryPublicKeyFingerprint"),
            true,
        );
        let now = OffsetDateTime::now_utc();
        let mut audit = row.get_document("audit").cloned().unwrap_or_default();
        audit.insert("lastAttemptAt", iso(now));
        row.insert("audit", audit);
        row.insert("lifecycle", "REGISTERING");
        row.remove("lastError");
        self.save(row, now).await?;
        let known = row.get_document("nodeIdentity").is_ok();
        let enrolled = row.get_document("enrollment").is_ok();
        let runtime = c.clone();
        let observed =
            tokio::task::spawn_blocking(move || match registry::observe_node(&runtime) {
                (_, Some(node)) => Ok(node),
                ("MISSING", _) if known || enrolled => Err("NODE_IDENTITY_MISSING"),
                ("MISSING", _) => {
                    registry::initialize_node(&runtime).map_err(|_| "NODE_IDENTITY_INVALID")
                }
                _ => Err("NODE_IDENTITY_INCOMPLETE"),
            })
            .await
            .map_err(|_| STORAGE)?;
        let node = match observed {
            Ok(n) => n,
            Err(code) => return self.fail(row, code).await,
        };
        if let Ok(identity) = row.get_document("nodeIdentity") {
            let fp = text(identity, "publicKeyFingerprint");
            if !fp.is_empty() && node.fingerprint != fp {
                return self.fail(row, "NODE_IDENTITY_CHANGED").await;
            }
        } else {
            let at = OffsetDateTime::now_utc();
            row.insert("nodeIdentity",doc!{"state":"READY","publicKeyFingerprint":&node.fingerprint,"initializedAt":iso(at)});
            self.save(row, at).await?;
        }
        let Ok(client) = Client::new(c) else {
            return self.fail(row, "REGISTRY_UNAVAILABLE").await;
        };
        let out = match client.enroll(node, !enrolled).await {
            Ok(out) => out,
            Err(e) => {
                return self
                    .fail(
                        row,
                        match e {
                            Missing => "LOCAL_STATE_MISSING",
                            Invalid => "LOCAL_STATE_INVALID",
                            Trust => "REGISTRY_IDENTITY_CHANGED",
                            Node => "NODE_IDENTITY_INVALID",
                            Unavailable => "REGISTRY_UNAVAILABLE",
                        },
                    )
                    .await;
            }
        };
        let at = OffsetDateTime::now_utc();
        row.insert("enrollment",doc!{"deploymentCode":&out.deployment_id,"installationTestBatchId":&out.batch_id,"installationTestAcceptedAt":&out.accepted_at,"installationTestLedgerIndex":out.ledger_index,"completedAt":iso(at)});
        row.insert("lifecycle", "REGISTERED");
        row.insert("enabled", true);
        row.get_document_mut("audit")
            .map_err(|_| STORAGE)?
            .insert("lastSuccessAt", iso(at));
        self.save(row, at).await?;
        Ok(Some(out))
    }

    pub async fn register(&self, q: RegistryRequest) -> Response<Value> {
        let url = q.registry_base_url.as_deref().unwrap_or_default().trim();
        let scope = q
            .expected_registry_scope
            .as_deref()
            .unwrap_or_default()
            .trim();
        if url.is_empty() || scope.is_empty() {
            return Err(BAD);
        }
        let (base, scope) = self.target(url, scope)?;
        let fresh = self.inspect_live(&base, &scope, "").await?;
        let mut row = self.load().await?;
        if !compatible(&row, &fresh) {
            return Err(CONFLICT);
        }
        let now = OffsetDateTime::now_utc();
        let request = doc! {"baseUrl":&base,"registryScope":&scope,"registryKeyId":text(&fresh,"registryKeyId"),"registryPublicKeyFingerprint":text(&fresh,"registryPublicKeyFingerprint"),"requestedAt":iso(now),"requestedBy":self.actor};
        self.select(&mut row, fresh, now);
        row.insert("registrationRequest", request);
        let out = self.synchronize(&mut row).await?;
        let created = out.as_ref().is_some_and(|e| !e.duplicate);
        let entry=out.map(|e|json!({"rowId":e.deployment_id,"view":"unclaimed","groupId":"","label":e.deployment_id,"avatarUrl":"","claimState":"unclaimed","eligibilityStatus":"inactive","deploymentCount":1,"weightNumerator":"0","weightDenominator":"1","shareNumerator":"0","shareDenominator":"1"}));
        Ok(
            json!({"status":self.to_status(&row).await?,"leaderboardEntry":entry,"leaderboardUpserts":entry.as_slice(),"removedLeaderboardEntryIds":[],"leaderboardTotalDelta":i32::from(created),"created":created}),
        )
    }

    pub async fn retry(&self) -> Response<Value> {
        let mut row = self.load().await?;
        if !row.get_bool("enabled").unwrap_or(false) {
            return Err(CONFLICT);
        }
        let selected = row.get_document("selection").map_err(|_| CONFLICT)?;
        match text(&row, "lifecycle") {
            "REGISTERED" => (),
            "ERROR" | "REGISTERING"
                if row
                    .get_document("registrationRequest")
                    .is_ok_and(|r| same_registry(selected, r)) =>
            {
                self.synchronize(&mut row).await?;
            }
            _ => return Err(CONFLICT),
        }
        self.to_status(&row).await
    }
}

impl OperatorRegistry<'_> {
    pub async fn disconnect(&self) -> Response<Value> {
        use super::{operator_claim, operator_network::leaderboard_row};
        let mut row = self.load().await?;
        let now = OffsetDateTime::now_utc();
        let mut entry = None;
        let mut removed = Vec::new();
        let id = row
            .get_document("enrollment")
            .ok()
            .map(|d| text(d, "deploymentCode"))
            .unwrap_or_default();
        let archive = if !id.is_empty() && row.get_document("selection").is_ok() {
            let n = self.network_for(&row, true).await.map_err(|_| GATEWAY)?;
            let prior = n.claim_status().await.map_err(|_| GATEWAY)?;
            let receipt = n
                .apply(registry::Action {
                    action: "deactivate-deployment".into(),
                    ..Default::default()
                })
                .await
                .map_err(|_| GATEWAY)?
                .receipt;
            if receipt.subject_deployment_id != id
                || prior.claimed
                    && (receipt.claim_state != "withdrawn" || receipt.group_id.is_empty())
                || !prior.group.is_empty()
                    && !receipt.group_id.is_empty()
                    && prior.group != receipt.group_id
            {
                return Err(GATEWAY);
            }
            let group = if receipt.group_id.is_empty() {
                prior.group
            } else {
                receipt.group_id.clone()
            };
            if !group.is_empty() {
                let (current, _) = n.claimed_rows(&group, "").await.map_err(|_| GATEWAY)?;
                if let Some(current) = current {
                    entry = Some(leaderboard_row(&current))
                } else {
                    removed.push(group)
                }
            }
            removed.push(id.to_owned());
            Some(
                n.archive(receipt, iso(now), self.actor.to_owned())
                    .await
                    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?,
            )
        } else {
            if row.get_document("enrollment").is_ok()
                || row.get_document("registrationRequest").is_ok()
                || matches!(
                    text(&row, "lifecycle"),
                    "REGISTERED" | "REGISTERING" | "ERROR"
                )
            {
                return Err(CONFLICT);
            }
            None
        };
        row.insert("enabled", false);
        row.insert("lifecycle", "UNCONFIGURED");
        for key in [
            "draftInspection",
            "selection",
            "registrationRequest",
            "enrollment",
            "lastError",
        ] {
            row.remove(key);
        }
        let mut audit = row.get_document("audit").cloned().unwrap_or_default();
        audit.insert("disabledAt", iso(now));
        audit.insert("disabledBy", self.actor);
        row.insert("audit", audit);
        if let Err(code) = self.save(&mut row, now).await {
            if let Some(archive) = archive {
                archive
                    .restore()
                    .await
                    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
            }
            return Err(code);
        }
        if archive.is_some() {
            self.db
                .collection::<Document>(operator_claim::COLLECTION)
                .delete_one(doc! {"_id":operator_claim::ID})
                .await
                .map_err(|_| STORAGE)?;
        }
        let delta = if entry.is_none() && !removed.is_empty() {
            -1
        } else {
            0
        };
        Ok(
            json!({"status":self.to_status(&row).await?,"leaderboardEntry":entry,"leaderboardUpserts":entry.as_slice(),"removedLeaderboardEntryIds":removed,"leaderboardTotalDelta":delta,"created":false}),
        )
    }
}
