use super::{
    Network,
    NetworkError::{self, Input, Local, Protocol},
    registry_action_journal::Entry,
    registry_local_store::{valid_id, valid_token},
    registry_operator_network::text,
    registry_preflight::VERSION,
};
use myscoutee_base::common::security::crypto::signatures::{
    canonical, sha256, utc_timestamp, valid_hash,
};
use serde::{Deserialize, Deserializer, Serialize};

pub(super) const PATH: &str = "/v1/operator/actions";

pub(super) fn nullable<'de, D: Deserializer<'de>, T: Deserialize<'de> + Default>(
    d: D,
) -> Result<T, D::Error> {
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}
pub(super) fn is_default<T: Default + PartialEq>(s: &T) -> bool {
    s == &T::default()
}

#[derive(Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Action {
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "is_default"
    )]
    pub idempotency_key: String,
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "is_default"
    )]
    pub action: String,
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "is_default"
    )]
    pub operator_name: String,
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "is_default"
    )]
    pub operator_avatar_url: String,
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "is_default"
    )]
    pub legal_name: String,
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "is_default"
    )]
    pub registration_number: String,
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "is_default"
    )]
    pub jurisdiction: String,
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "is_default"
    )]
    pub registered_address: String,
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "is_default"
    )]
    pub website: String,
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "is_default"
    )]
    pub verification_contact_name: String,
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "is_default"
    )]
    pub verification_contact_role: String,
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "is_default"
    )]
    pub verification_contact_email: String,
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "is_default"
    )]
    pub authority_attested: bool,
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "is_default"
    )]
    pub token_ttl_seconds: i64,
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "is_default"
    )]
    pub token_id: String,
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "is_default"
    )]
    pub link_id: String,
    #[serde(skip)]
    pub client_token: String,
}
#[derive(Serialize, Deserialize, PartialEq, Eq)]
pub struct ActionReceipt {
    pub audit_index: i64,
    pub audit_hash: String,
    pub previous_audit_hash: String,
    pub action_id: String,
    pub deployment_id: String,
    pub subject_deployment_id: String,
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "String::is_empty"
    )]
    pub related_deployment_id: String,
    pub action: String,
    pub accepted_at: String,
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "String::is_empty"
    )]
    pub claim_state: String,
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "String::is_empty"
    )]
    pub group_id: String,
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "String::is_empty"
    )]
    pub link_id: String,
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "String::is_empty"
    )]
    pub token_id: String,
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "String::is_empty"
    )]
    pub client_token: String,
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "String::is_empty"
    )]
    pub client_token_hash: String,
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "String::is_empty"
    )]
    pub source_claim_action_id: String,
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "String::is_empty"
    )]
    pub source_private_record_hash: String,
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "String::is_empty"
    )]
    pub token_expires_at: String,
    pub registry_scope: String,
    pub registry_key_id: String,
    pub signature: String,
}

#[derive(Deserialize)]
struct ActionResponse {
    protocol_version: String,
    registry_scope: String,
    duplicate: bool,
    receipt: ActionReceipt,
}
pub struct Outcome {
    pub duplicate: bool,
    pub idempotency_key: String,
    pub client_token: Option<String>,
    pub receipt: ActionReceipt,
}

fn valid_contact(mail: &str) -> bool {
    let Some((local, domain)) = mail.split_once('@') else {
        return false;
    };
    mail.len() <= 254
        && !local.is_empty()
        && local.len() <= 64
        && !local.starts_with('.')
        && !local.ends_with('.')
        && !local.contains("..")
        && local.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || b"!#$%&'*+/=?^_`{|}~.-".contains(&b)
        })
        && domain.contains('.')
        && domain.split('.').all(|s| {
            (1..=63).contains(&s.len())
                && !s.starts_with('-')
                && !s.ends_with('-')
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}
pub(super) fn https(raw: &str) -> bool {
    raw.len() <= 2048
        && raw.starts_with("https://")
        && !raw.contains(['#', ' ', '\t', '\n', '\r', '\\'])
        && !raw[8..].split('/').next().unwrap_or_default().contains('@')
        && reqwest::Url::parse(raw)
            .is_ok_and(|u| u.has_host() && u.username().is_empty() && u.password().is_none())
}
impl Action {
    fn normalize(&mut self) -> Result<(), NetworkError> {
        for s in [
            &mut self.action,
            &mut self.operator_name,
            &mut self.operator_avatar_url,
            &mut self.client_token,
            &mut self.token_id,
            &mut self.link_id,
            &mut self.idempotency_key,
        ] {
            if s.trim() != s {
                *s = s.trim().to_owned()
            }
        }
        let a = self.action.as_str();
        if !self.idempotency_key.is_empty() && !valid_token(&self.idempotency_key)
            || !self.operator_name.is_empty()
            || a != "claim" && !self.operator_avatar_url.is_empty()
            || a != "redeem-client-token" && !self.client_token.is_empty()
            || a != "issue-client-token" && self.token_ttl_seconds != 0
            || a != "revoke-client-token" && !self.token_id.is_empty()
            || a != "revoke-group-link" && !self.link_id.is_empty()
        {
            return Err(Input);
        }
        match a {
            "claim" => {
                let field = |s: &str, max: usize| s.len() <= max && s.trim() == s && text(s);
                if !field(&self.legal_name, 160)
                    || !field(&self.registration_number, 80)
                    || !field(&self.jurisdiction, 80)
                    || !field(&self.registered_address, 500)
                    || !https(&self.website)
                    || !field(&self.verification_contact_name, 120)
                    || !field(&self.verification_contact_role, 120)
                    || !valid_contact(&self.verification_contact_email)
                    || !self.authority_attested
                    || !self.operator_avatar_url.is_empty() && !https(&self.operator_avatar_url)
                {
                    return Err(Input);
                }
            }
            "issue-client-token" => {
                if self.token_ttl_seconds == 0 {
                    self.token_ttl_seconds = 300
                }
                if !(60..=3600).contains(&self.token_ttl_seconds) {
                    return Err(Input);
                }
            }
            "revoke-client-token" if valid_id(&self.token_id, "opt_") => (),
            "revoke-group-link" if valid_id(&self.link_id, "opl_") => (),
            "redeem-client-token" if valid_token(&self.client_token) => (),
            "withdraw-claim" | "deactivate-deployment" | "reactivate-deployment" => (),
            _ => return Err(Input),
        }
        Ok(())
    }
    pub(super) fn structured(&self) -> bool {
        self.action == "claim" && !self.legal_name.is_empty()
    }
    pub(super) fn payload(&self, token_hash: &str) -> Result<String, NetworkError> {
        let a = self;
        let data = if a.structured() {
            canonical(
                true,
                &[
                    "myscoutee-registry-operator-claim-payload-v2",
                    "claim",
                    &a.legal_name,
                    &a.registration_number,
                    &a.jurisdiction,
                    &a.registered_address,
                    &a.website,
                    &a.verification_contact_name,
                    &a.verification_contact_role,
                    &a.verification_contact_email,
                    &a.authority_attested.to_string(),
                    &a.operator_avatar_url,
                ],
            )?
        } else {
            canonical(
                true,
                &[
                    "myscoutee-registry-operator-action-payload-v1",
                    &a.action,
                    &a.operator_name,
                    &a.operator_avatar_url,
                    token_hash,
                    &a.token_ttl_seconds.to_string(),
                    &a.token_id,
                    &a.link_id,
                ],
            )?
        };
        Ok(sha256(&data))
    }
}
impl ActionReceipt {
    pub(super) fn token_claim(&self) -> bool {
        self.action == "redeem-client-token"
            && self.claim_state == "pending-review"
            && self.link_id.is_empty()
    }
    fn messages(&self, payload_hash: &str) -> Result<(String, Vec<u8>), NetworkError> {
        let r = self;
        let v2 = r.token_claim();
        let index = r.audit_index.to_string();
        let audit = if v2 {
            "myscoutee-registry-operator-audit-v2"
        } else {
            "myscoutee-registry-operator-audit-v1"
        };
        let receipt = if v2 {
            "myscoutee-registry-operator-action-receipt-v2"
        } else {
            "myscoutee-registry-operator-action-receipt-v1"
        };
        let common = [
            r.action_id.as_str(),
            &r.deployment_id,
            &r.subject_deployment_id,
            &r.related_deployment_id,
            &r.action,
        ];
        let mut audit_parts = vec![audit, &index];
        let mut signed = vec![receipt, &index, &r.audit_hash, &r.previous_audit_hash];
        audit_parts.extend(common);
        signed.extend(common);
        audit_parts.push(payload_hash);
        for parts in [&mut audit_parts, &mut signed] {
            parts.extend([
                r.accepted_at.as_str(),
                &r.claim_state,
                &r.group_id,
                &r.link_id,
                &r.token_id,
                &r.client_token_hash,
            ]);
            if v2 {
                parts.extend([
                    r.source_claim_action_id.as_str(),
                    &r.source_private_record_hash,
                ])
            }
            parts.push(&r.token_expires_at);
        }
        audit_parts.push(&r.previous_audit_hash);
        signed.extend([r.registry_scope.as_str(), &r.registry_key_id]);
        Ok((
            sha256(&canonical(true, &audit_parts)?),
            canonical(true, &signed)?,
        ))
    }
}
impl Network {
    pub(super) fn verify_action(
        &self,
        q: &Action,
        hash: &str,
        token_hash: &str,
        duplicate: bool,
        r: &ActionReceipt,
    ) -> Result<(), NetworkError> {
        let optional = |s: &str, prefix: &str| s.is_empty() || valid_id(s, prefix);
        if r.audit_index <= 0
            || !valid_hash(&r.previous_audit_hash)
            || !valid_id(&r.action_id, "opa_")
            || !valid_id(&r.subject_deployment_id, "dep_")
            || !optional(&r.related_deployment_id, "dep_")
            || utc_timestamp(&r.accepted_at).is_err()
            || r.deployment_id != self.deployment_id()
            || q.action != r.action
            || r.registry_scope != self.state.registry_scope
            || r.registry_key_id != self.key_id()
            || !optional(&r.group_id, "opg_")
            || !optional(&r.link_id, "opl_")
            || !optional(&r.token_id, "opt_")
            || !r.token_expires_at.is_empty() && utc_timestamp(&r.token_expires_at).is_err()
            || !r.client_token_hash.is_empty() && !valid_hash(&r.client_token_hash)
        {
            return Err(Protocol);
        }
        if r.token_claim() {
            if !valid_id(&r.source_claim_action_id, "opa_")
                || !valid_hash(&r.source_private_record_hash)
                || r.group_id.is_empty()
                || r.related_deployment_id.is_empty()
                || r.subject_deployment_id != self.deployment_id()
                || r.token_id.is_empty()
            {
                return Err(Protocol);
            }
        } else if !r.source_claim_action_id.is_empty() || !r.source_private_record_hash.is_empty() {
            return Err(Protocol);
        }
        if q.structured() && (r.claim_state != "pending-review" || r.group_id.is_empty())
            || r.action == "deactivate-deployment"
                && (!r.group_id.is_empty()) != (r.claim_state == "withdrawn")
        {
            return Err(Protocol);
        }
        let (audit, msg) = r.messages(hash)?;
        if audit != r.audit_hash || !self.key.verify_base64(&msg, &r.signature)? {
            return Err(Protocol);
        }
        if r.action == "issue-client-token" {
            if r.token_id.is_empty()
                || r.client_token_hash.is_empty()
                || r.token_expires_at.is_empty()
            {
                return Err(Protocol);
            }
            if !duplicate {
                if !valid_token(&r.client_token)
                    || sha256(r.client_token.as_bytes()) != r.client_token_hash
                {
                    return Err(Protocol);
                }
                return Ok(());
            }
        }
        if !r.client_token.is_empty()
            || r.action == "redeem-client-token" && r.client_token_hash != token_hash
        {
            return Err(Protocol);
        }
        Ok(())
    }
    pub async fn apply(&self, mut q: Action) -> Result<Outcome, NetworkError> {
        q.normalize()?;
        let token_hash = if q.client_token.is_empty() {
            String::new()
        } else {
            sha256(q.client_token.as_bytes())
        };
        let hash = q.payload(&token_hash)?;
        if q.idempotency_key.is_empty() {
            q.idempotency_key = self.action_key(&q, &hash, &token_hash).await?
        }
        let mut payload = serde_json::to_value(&q).map_err(|_| Input)?;
        payload["deployment_id"] = self.deployment_id().into();
        if !q.client_token.is_empty() {
            payload["client_token"] = std::mem::take(&mut q.client_token).into()
        }
        let request = self.node.request(
            PATH,
            &self.state.registry_scope,
            self.deployment_id(),
            &q.idempotency_key,
            &hash,
            payload,
        )?;
        let mut out: ActionResponse = self.client.post(PATH, &request).await?;
        if out.protocol_version != VERSION || out.registry_scope != self.state.registry_scope {
            return Err(Protocol);
        }
        self.verify_action(&q, &hash, &token_hash, out.duplicate, &out.receipt)?;
        let plain = std::mem::take(&mut out.receipt.client_token);
        let field = |k: &str| request[k].as_str().map(str::to_owned).ok_or(Local);
        let entry = Entry {
            schema_version: 1,
            protocol_version: VERSION.into(),
            registry_scope: self.state.registry_scope.clone(),
            deployment_id: self.deployment_id().to_owned(),
            request_timestamp: field("timestamp")?,
            nonce: field("nonce")?,
            request_signature: field("signature")?,
            command: q,
            client_token_hash: token_hash,
            payload_hash: hash,
            receipt: out.receipt,
        };
        let entry = self.save_entry(entry).await?;
        Ok(Outcome {
            duplicate: out.duplicate,
            idempotency_key: entry.command.idempotency_key,
            client_token: (!plain.is_empty()).then_some(plain),
            receipt: entry.receipt,
        })
    }
}
