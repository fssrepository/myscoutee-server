use super::{
    Network,
    NetworkError::{self, Local, Protocol},
    registry_action_journal::Entry,
    registry_leaderboard::{Leaderboard, Row},
    registry_local_store::{read, valid_id, write},
    registry_operator_actions::{is_default, nullable},
    registry_operator_network::{head, text},
    registry_preflight::VERSION,
};
use myscoutee_base::common::security::crypto::signatures::{canonical, utc_timestamp, valid_hash};
use serde::{Deserialize, Serialize};
use tokio::task::spawn_blocking;

#[derive(Deserialize, Serialize, PartialEq, Eq)]
struct Status {
    deployment_id: String,
    claim_action_id: String,
    claim_audit_index: i64,
    claim_audit_hash: String,
    group_id: String,
    legal_name: String,
    verification_status: String,
    submitted_at: String,
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "is_default"
    )]
    review_id: String,
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "is_default"
    )]
    review_index: i64,
    review_hash: String,
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "is_default"
    )]
    approved_at: String,
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "is_default"
    )]
    eligibility_status: String,
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "is_default"
    )]
    eligibility_id: String,
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "is_default"
    )]
    eligibility_index: i64,
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "is_default"
    )]
    eligibility_hash: String,
    registry_scope: String,
    registry_key_id: String,
    signature: String,
}
#[derive(Serialize, Deserialize)]
struct Evidence {
    schema_version: u32,
    status: Status,
}
#[derive(Deserialize)]
struct ClaimResponse {
    protocol_version: String,
    registry_scope: String,
    status: Status,
}

#[derive(Default)]
pub struct ClaimStatus {
    pub claimed: bool,
    pub claimed_at: String,
    pub name: String,
    pub avatar: String,
    pub group: String,
    pub link: String,
    pub capability: String,
    pub reason: String,
    pub status: String,
    pub submitted_at: String,
    pub legal_name: String,
    pub eligibility: String,
}
impl ClaimStatus {
    fn apply(&mut self, v: &Status, withdrawn: bool) {
        self.status.clone_from(&v.verification_status);
        self.submitted_at.clone_from(&v.submitted_at);
        self.legal_name.clone_from(&v.legal_name);
        self.name.clone_from(&v.legal_name);
        self.eligibility.clone_from(&v.eligibility_status);
        if withdrawn || v.verification_status == "WITHDRAWN" {
            self.status = "WITHDRAWN".into();
            self.eligibility = "inactive".into();
            self.claimed = false;
            self.claimed_at.clear();
            self.group.clear();
            self.link.clear();
        }
    }
    fn replay<'a>(&mut self, id: &str, entries: &'a [Entry]) -> (Option<&'a Entry>, bool) {
        let mut own = String::new();
        let mut claim = None;
        let mut withdrawn = false;
        for e in entries {
            let r = &e.receipt;
            match e.action() {
                "claim" => {
                    self.claimed = true;
                    self.claimed_at.clone_from(&r.accepted_at);
                    self.avatar.clone_from(&e.command.operator_avatar_url);
                    self.group.clone_from(&r.group_id);
                    self.link.clear();
                    own.clone_from(&r.group_id);
                    withdrawn = false;
                    if e.command.structured() {
                        claim = Some(e);
                        self.name.clone_from(&e.command.legal_name)
                    } else {
                        claim = None;
                        self.name.clone_from(&e.command.operator_name)
                    }
                }
                "withdraw-claim" | "deactivate-deployment" => {
                    self.claimed = false;
                    self.claimed_at.clear();
                    self.link.clear();
                    self.group.clear();
                    if e.action() == "withdraw-claim" {
                        self.group.clone_from(&r.group_id)
                    }
                    withdrawn = claim.is_some()
                }
                "redeem-client-token" => {
                    self.claimed = true;
                    self.group.clone_from(&r.group_id);
                    self.link.clone_from(&r.link_id);
                    if r.token_claim() {
                        self.claimed_at.clone_from(&r.accepted_at);
                        claim = Some(e);
                        withdrawn = false;
                        own.clone_from(&r.group_id)
                    }
                }
                "revoke-group-link" if r.subject_deployment_id == id => {
                    self.group.clone_from(&own);
                    self.link.clear()
                }
                _ => (),
            }
        }
        self.status = if self.claimed {
            "VERIFIED"
        } else {
            "NOT_SUBMITTED"
        }
        .into();
        if let Some(e) = claim {
            self.submitted_at.clone_from(&e.receipt.accepted_at);
            self.status = if withdrawn {
                "WITHDRAWN"
            } else {
                "PENDING_REVIEW"
            }
            .into();
            if e.command.structured() {
                self.legal_name.clone_from(&e.command.legal_name);
                self.name.clone_from(&self.legal_name)
            }
        }
        (claim, withdrawn)
    }
}
impl Status {
    fn newer(&self, old: &Self) -> bool {
        let a = old;
        let b = self;
        if a.claim_action_id != b.claim_action_id {
            return b.claim_audit_index > a.claim_audit_index;
        }
        let rank = |s: &str| match s {
            "PENDING_REVIEW" => 0,
            "WITHDRAWN" => 2,
            _ => 1,
        };
        if a.claim_audit_index != b.claim_audit_index
            || a.claim_audit_hash != b.claim_audit_hash
            || rank(&b.verification_status) < rank(&a.verification_status)
        {
            return false;
        }
        if !a.review_id.is_empty()
            && (a.review_id != b.review_id
                || a.review_index != b.review_index
                || a.review_hash != b.review_hash
                || a.approved_at != b.approved_at)
        {
            return false;
        }
        if !a.eligibility_status.is_empty()
            && (b.eligibility_index < a.eligibility_index
                || b.eligibility_index == a.eligibility_index
                    && (b.eligibility_id != a.eligibility_id
                        || b.eligibility_hash != a.eligibility_hash
                        || a.verification_status == "APPROVED"
                            && b.verification_status == "APPROVED"
                            && a.eligibility_status != b.eligibility_status))
        {
            return false;
        }
        a.verification_status != "WITHDRAWN" || a.review_id == b.review_id
    }
}
impl Network {
    pub fn scope(&self) -> &str {
        &self.state.registry_scope
    }
    fn verify_status(
        &self,
        s: &Status,
        claim: Option<&Entry>,
        legacy: bool,
    ) -> Result<(), NetworkError> {
        if s.deployment_id != self.deployment_id()
            || s.registry_scope != self.scope()
            || s.registry_key_id != self.key_id()
            || !valid_id(&s.claim_action_id, "opa_")
            || s.claim_audit_index <= 0
            || !valid_hash(&s.claim_audit_hash)
            || !valid_id(&s.group_id, "opg_")
            || !text(&s.legal_name)
            || s.legal_name.len() > 160
            || utc_timestamp(&s.submitted_at).is_err()
            || !head(s.review_index, &s.review_hash)
            || s.review_id.is_empty() != (s.review_index == 0)
            || !s.review_id.is_empty() && !valid_id(&s.review_id, "opr_")
            || !s.approved_at.is_empty()
                && (s.review_id.is_empty() || utc_timestamp(&s.approved_at).is_err())
        {
            return Err(Protocol);
        }
        match s.verification_status.as_str() {
            "APPROVED" if !s.approved_at.is_empty() => (),
            "REJECTED" if !s.review_id.is_empty() && s.approved_at.is_empty() => (),
            "PENDING_REVIEW" if s.review_id.is_empty() => (),
            "WITHDRAWN" => (),
            _ => return Err(Protocol),
        }
        if let Some(e) = claim {
            let r = &e.receipt;
            if !e.boundary()
                || r.action_id != s.claim_action_id
                || r.audit_index != s.claim_audit_index
                || r.audit_hash != s.claim_audit_hash
                || r.group_id != s.group_id
                || e.command.structured() && e.command.legal_name != s.legal_name
                || r.accepted_at != s.submitted_at
            {
                return Err(Protocol);
            }
        } else if legacy
            || s.verification_status != "WITHDRAWN"
            || s.eligibility_status != "inactive"
        {
            return Err(Protocol);
        }
        let label = if legacy {
            "myscoutee-registry-operator-claim-status-receipt-v1"
        } else {
            "myscoutee-registry-operator-claim-status-receipt-v2"
        };
        let index = s.claim_audit_index.to_string();
        let review = s.review_index.to_string();
        let eligibility = s.eligibility_index.to_string();
        let mut fields = vec![
            label,
            &s.deployment_id,
            &s.claim_action_id,
            &index,
            &s.claim_audit_hash,
            &s.group_id,
            &s.legal_name,
            &s.verification_status,
            &s.submitted_at,
            &s.review_id,
            &review,
            &s.review_hash,
            &s.approved_at,
        ];
        if legacy {
            if !s.eligibility_status.is_empty()
                || !s.eligibility_id.is_empty()
                || s.eligibility_index != 0
                || !s.eligibility_hash.is_empty()
            {
                return Err(Protocol);
            }
        } else {
            if !head(s.eligibility_index, &s.eligibility_hash)
                || s.eligibility_id.is_empty() != (s.eligibility_index == 0)
                || !s.eligibility_id.is_empty() && !valid_id(&s.eligibility_id, "ope_")
                || s.eligibility_status == "suspended" && s.eligibility_index == 0
            {
                return Err(Protocol);
            }
            if s.verification_status == "APPROVED" {
                if !matches!(s.eligibility_status.as_str(), "active" | "suspended") {
                    return Err(Protocol);
                }
            } else if s.eligibility_status != "inactive" {
                return Err(Protocol);
            }
            fields.extend([
                s.eligibility_status.as_str(),
                &s.eligibility_id,
                &eligibility,
                &s.eligibility_hash,
            ]);
        }
        fields.extend([s.registry_scope.as_str(), &s.registry_key_id]);
        if !self
            .key
            .verify_base64(&canonical(true, &fields)?, &s.signature)?
        {
            return Err(Protocol);
        }
        Ok(())
    }
    pub async fn claim_status(&self) -> Result<ClaimStatus, NetworkError> {
        let entries = self.journal().await?;
        let mut s = ClaimStatus {
            capability: "AVAILABLE".into(),
            ..Default::default()
        };
        let (claim, withdrawn) = s.replay(self.deployment_id(), &entries);
        let file = self.store.0.join("receipts/operator-claim-status.json");
        let mut previous = None;
        if claim.is_some() {
            let path = file.clone();
            if let Some(old) = spawn_blocking(move || read::<Evidence>(&path))
                .await
                .map_err(|_| Local)?
                .map_err(|_| Local)?
            {
                if !matches!(old.schema_version, 1 | 2) {
                    return Err(Local);
                }
                let prior = entries
                    .iter()
                    .find(|e| e.receipt.action_id == old.status.claim_action_id)
                    .ok_or(Local)?;
                self.verify_status(&old.status, Some(prior), old.schema_version == 1)
                    .map_err(|_| Local)?;
                s.apply(&old.status, withdrawn);
                previous = Some(old.status);
            }
        }
        let result = self
            .client
            .get::<ClaimResponse>(&format!("/v1/operator/claims/{}", self.deployment_id()))
            .await
            .map_err(NetworkError::from);
        let response = match result {
            Err(NetworkError::Remote(e)) if e.status == 404 && e.code == "not_found" => {
                s.capability = "BACKEND_UNAVAILABLE".into();
                s.reason = "operator.claim.verification.backend.unavailable".into();
                return Ok(s);
            }
            Err(NetworkError::Remote(e))
                if claim.is_none() && e.status == 404 && e.code == "operator_claim_not_found" =>
            {
                return Ok(s);
            }
            other => other?,
        };
        let v = response.status;
        if response.protocol_version != VERSION
            || response.registry_scope != self.scope()
            || previous.as_ref().is_some_and(|p| !v.newer(p))
            || withdrawn && v.verification_status != "WITHDRAWN"
        {
            return Err(Protocol);
        }
        self.verify_status(&v, claim, false)?;
        if claim.is_some() {
            s.apply(&v, false);
            if previous.as_ref() != Some(&v) {
                spawn_blocking(move || {
                    write(
                        &file,
                        &Evidence {
                            schema_version: 2,
                            status: v,
                        },
                        true,
                    )
                })
                .await
                .map_err(|_| Local)?
                .map_err(|_| Local)?;
            }
        }
        Ok(s)
    }
    pub(crate) async fn claimed_rows(
        &self,
        current: &str,
        previous: &str,
    ) -> Result<(Option<Row>, Option<Row>), NetworkError> {
        if current.is_empty() {
            return Err(Protocol);
        }
        let previous = if previous == current { "" } else { previous };
        let (mut first, mut second) = (None, None);
        let mut cursor = String::new();
        for _ in 0..1000 {
            let Leaderboard::Rows(page) = self
                .leaderboard("claimed", "", "", Some(100), &cursor)
                .await?
            else {
                return Err(Protocol);
            };
            for row in page.items {
                if row.group_id.as_deref() == Some(current) {
                    first = Some(row)
                } else if !previous.is_empty() && row.group_id.as_deref() == Some(previous) {
                    second = Some(row)
                }
            }
            cursor = page.next_cursor.unwrap_or_default();
            if first.is_some() && (previous.is_empty() || second.is_some()) || cursor.is_empty() {
                return Ok((first, second));
            }
        }
        Err(Protocol)
    }
}
