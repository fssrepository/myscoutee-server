use super::{
    Network,
    NetworkError::{self, Input, Protocol},
    registry_enrollment::digest,
    registry_local_store::{period, valid_id},
    registry_operator_network::{ZERO, decode_cursor, head, rational, text},
};
use myscoutee_base::common::security::crypto::signatures::{canonical, utc_timestamp, valid_hash};
use serde::Deserialize;

#[derive(Deserialize)]

pub(crate) struct Snapshot {
    pub snapshot_id: String,
    pub formula_version: String,
    pub ruleset_version: String,
    pub through_period: String,
    pub through_ledger_index: i64,
    pub through_audit_index: i64,
    pub through_review_index: i64,
    pub through_eligibility_index: i64,
    pub through_transfer_event_index: i64,
    pub ledger_head_hash: String,
    pub audit_head_hash: String,
    pub review_head_hash: String,
    pub eligibility_head_hash: String,
    pub transfer_event_head_hash: String,
    pub founder_units_numerator: String,
    pub founder_units_denominator: String,
    pub founder_share_numerator: String,
    pub founder_share_denominator: String,
    pub measured_weight_numerator: String,
    pub measured_weight_denominator: String,
    pub claimed_weight_numerator: String,
    pub claimed_weight_denominator: String,
    pub created_at: String,
    pub snapshot_hash: String,
    pub registry_scope: String,
    pub registry_key_id: String,
    pub signature: String,
}

#[derive(Deserialize)]

pub(crate) struct Row {
    pub row_id: String,
    pub view: String,
    pub group_id: Option<String>,
    pub label: String,
    pub avatar_url: Option<String>,
    pub claim_state: String,
    pub eligibility_status: String,
    pub deployment_count: i64,
    pub weight_numerator: String,
    pub weight_denominator: String,
    pub share_numerator: String,
    pub share_denominator: String,
}

#[derive(Deserialize)]

pub(crate) struct Deployment {
    pub deployment_id: String,
    pub group_id: Option<String>,
    pub claim_state: String,
    pub eligibility_status: String,
    pub membership_state: String,
    pub weight_numerator: String,
    pub weight_denominator: String,
    pub share_numerator: String,
    pub share_denominator: String,
}

#[derive(Deserialize)]
pub(crate) struct Page<T> {
    pub snapshot: Snapshot,
    pub group_id: Option<String>,
    pub view: Option<String>,
    pub items: Vec<T>,
    pub next_cursor: Option<String>,
}
pub(crate) enum Leaderboard {
    Rows(Page<Row>),
    Deployments(Page<Deployment>),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Cursor {
    pub snapshot_id: String,
    pub through_period: String,
    pub through_ledger_index: i64,
    pub through_audit_index: i64,
    pub through_review_index: i64,
    pub through_eligibility_index: i64,
    pub through_transfer_event_index: Option<i64>,
    pub ledger_head_hash: String,
    pub audit_head_hash: String,
    pub review_head_hash: String,
    pub eligibility_head_hash: String,
    pub transfer_event_head_hash: Option<String>,
    pub created_at: String,
    version: u8,
    kind: String,
    view: String,
    group_id: Option<String>,
    from_period: String,
    after_weight: i64,
    after_id: String,
}

impl Cursor {
    fn matches(&self, s: &Snapshot) -> bool {
        self.snapshot_id == s.snapshot_id
            && self.through_period == s.through_period
            && self.through_ledger_index == s.through_ledger_index
            && self.through_audit_index == s.through_audit_index
            && self.through_review_index == s.through_review_index
            && self.through_eligibility_index == s.through_eligibility_index
            && self.through_transfer_event_index.as_ref() == Some(&s.through_transfer_event_index)
            && self.ledger_head_hash == s.ledger_head_hash
            && self.audit_head_hash == s.audit_head_hash
            && self.review_head_hash == s.review_head_hash
            && self.eligibility_head_hash == s.eligibility_head_hash
            && self.transfer_event_head_hash.as_ref() == Some(&s.transfer_event_head_hash)
            && self.created_at == s.created_at
    }
}
fn eligibility(view: &str, claim: &str, status: &str) -> bool {
    match view {
        "founder" => status == "active",
        "unclaimed" => status == "inactive",
        "claimed" => matches!(
            status,
            "active" | "inactive" | "suspended" | "partially-suspended"
        ),
        _ => match claim {
            "claimed" => status == "active",
            "approved" => matches!(status, "active" | "suspended"),
            _ => status == "inactive",
        },
    }
}
impl Network {
    fn cursor(&self, raw: &str, view: &str, group: &str) -> Result<Option<Cursor>, NetworkError> {
        if raw.is_empty() {
            return Ok(None);
        }
        let (data, sig) = decode_cursor(raw)?;
        let mut c: Cursor = serde_json::from_slice(&data).map_err(|_| Input)?;
        match c.version {
            2 if c.through_transfer_event_index.is_none()
                && c.transfer_event_head_hash.is_none() =>
            {
                c.through_transfer_event_index = Some(0);
                c.transfer_event_head_hash = Some(ZERO.to_owned())
            }
            3 => (),
            _ => return Err(Input),
        }
        let mut msg =
            format!("myscoutee-registry-leaderboard-cursor-v{}\n", c.version).into_bytes();
        msg.extend_from_slice(&data);
        let kind = if group.is_empty() {
            "rows"
        } else {
            "deployments"
        };
        if !self.key.verify(&msg, &sig)
            || c.kind != kind
            || c.view != view
            || c.group_id.as_deref().unwrap_or_default() != group
            || c.after_weight < 0
            || c.after_id.trim().is_empty()
            || !valid_id(&c.snapshot_id, "snap_")
            || !period(&c.from_period)
            || !period(&c.through_period)
            || c.through_ledger_index < 0
            || c.through_audit_index < 0
            || !valid_hash(&c.ledger_head_hash)
            || !valid_hash(&c.audit_head_hash)
            || !head(c.through_review_index, &c.review_head_hash)
            || !head(c.through_eligibility_index, &c.eligibility_head_hash)
            || !head(
                c.through_transfer_event_index.ok_or(Input)?,
                c.transfer_event_head_hash.as_deref().ok_or(Input)?,
            )
            || utc_timestamp(&c.created_at).is_err()
        {
            return Err(Input);
        }
        Ok(Some(c))
    }

    fn verify_snapshot(&self, s: &Snapshot) -> Result<(), NetworkError> {
        if !valid_id(&s.snapshot_id, "snap_")
            || s.formula_version != "six-complete-month-average-v1"
            || s.ruleset_version != "qmau-v1"
            || !period(&s.through_period)
            || s.through_ledger_index < 0
            || s.through_audit_index < 0
            || !valid_hash(&s.ledger_head_hash)
            || !valid_hash(&s.audit_head_hash)
            || !head(s.through_review_index, &s.review_head_hash)
            || !head(s.through_eligibility_index, &s.eligibility_head_hash)
            || !head(s.through_transfer_event_index, &s.transfer_event_head_hash)
            || !rational(&s.founder_units_numerator, &s.founder_units_denominator)
            || !rational(&s.founder_share_numerator, &s.founder_share_denominator)
            || !rational(&s.measured_weight_numerator, &s.measured_weight_denominator)
            || !rational(&s.claimed_weight_numerator, &s.claimed_weight_denominator)
            || utc_timestamp(&s.created_at).is_err()
            || s.registry_scope != self.state.registry_scope
            || s.registry_key_id != self.key_id()
        {
            return Err(Protocol);
        }
        let hash = digest(&[
            "myscoutee-registry-leaderboard-snapshot-hash-v3",
            &s.snapshot_id,
            &s.formula_version,
            &s.ruleset_version,
            &s.through_period,
            &s.through_ledger_index.to_string(),
            &s.through_audit_index.to_string(),
            &s.through_review_index.to_string(),
            &s.through_eligibility_index.to_string(),
            &s.through_transfer_event_index.to_string(),
            &s.ledger_head_hash,
            &s.audit_head_hash,
            &s.review_head_hash,
            &s.eligibility_head_hash,
            &s.transfer_event_head_hash,
            &s.founder_units_numerator,
            &s.founder_units_denominator,
            &s.founder_share_numerator,
            &s.founder_share_denominator,
            &s.measured_weight_numerator,
            &s.measured_weight_denominator,
            &s.claimed_weight_numerator,
            &s.claimed_weight_denominator,
            &s.created_at,
            &s.registry_scope,
            &s.registry_key_id,
        ])?;
        let msg = canonical(
            false,
            &[
                "myscoutee-registry-leaderboard-snapshot-receipt-v1",
                &hash,
                &s.registry_key_id,
            ],
        )?;
        if hash != s.snapshot_hash || !self.key.verify_base64(&msg, &s.signature)? {
            return Err(Protocol);
        }
        Ok(())
    }

    pub(crate) async fn leaderboard(
        &self,
        view: &str,
        group: &str,
        through: &str,
        limit: Option<i32>,
        cursor: &str,
    ) -> Result<Leaderboard, NetworkError> {
        let group = group.trim();
        let view = if view.trim().is_empty() || !group.is_empty() {
            "claimed"
        } else {
            view.trim()
        };
        if !matches!(view, "founder" | "claimed" | "unclaimed")
            || !group.is_empty() && !valid_id(group, "opg_")
            || !through.is_empty() && !period(through)
            || limit.is_some_and(|l| !(1..=100).contains(&l))
        {
            return Err(Input);
        }
        let prior = self.cursor(cursor, view, group)?;
        let path = if group.is_empty() {
            "/v1/leaderboard".to_owned()
        } else {
            format!("/v1/leaderboard/groups/{group}/deployments")
        };
        let mut params = Vec::new();
        if group.is_empty() {
            params.push(("view", view))
        }
        if !through.is_empty() {
            params.push(("through_period", through))
        }
        let count = limit.map(|n| n.to_string());
        if let Some(s) = count.as_deref() {
            params.push(("limit", s))
        }
        if prior.is_some() {
            params.push(("cursor", cursor))
        }
        let check = |s: &Snapshot, next: Option<&str>| -> Result<(), NetworkError> {
            self.verify_snapshot(s)?;
            let next = self
                .cursor(next.unwrap_or_default(), view, group)
                .map_err(|_| Protocol)?;
            if prior.as_ref().is_some_and(|c| !c.matches(s)) || next.is_some_and(|c| !c.matches(s))
            {
                return Err(Protocol);
            }
            Ok(())
        };
        if group.is_empty() {
            let page: Page<Row> = self.client.query(&path, &params).await?;
            check(&page.snapshot, page.next_cursor.as_deref())?;
            if page.view.as_deref() != Some(view)
                || page.items.iter().any(|r| {
                    r.view != view
                        || !text(&r.row_id)
                        || !text(&r.label)
                        || r.avatar_url
                            .as_deref()
                            .is_some_and(|a| a.contains(['\r', '\n']))
                        || !text(&r.claim_state)
                        || !eligibility(view, &r.claim_state, &r.eligibility_status)
                        || r.deployment_count < 0
                        || r.group_id
                            .as_deref()
                            .is_some_and(|g| !g.is_empty() && !valid_id(g, "opg_"))
                        || !rational(&r.weight_numerator, &r.weight_denominator)
                        || !rational(&r.share_numerator, &r.share_denominator)
                })
            {
                return Err(Protocol);
            }
            Ok(Leaderboard::Rows(page))
        } else {
            let page: Page<Deployment> = self.client.query(&path, &params).await?;
            check(&page.snapshot, page.next_cursor.as_deref())?;
            if page.group_id.as_deref() != Some(group)
                || page.items.iter().any(|d| {
                    !valid_id(&d.deployment_id, "dep_")
                        || d.group_id.as_deref() != Some(group)
                        || !text(&d.claim_state)
                        || !text(&d.membership_state)
                        || !eligibility("", &d.claim_state, &d.eligibility_status)
                        || !rational(&d.weight_numerator, &d.weight_denominator)
                        || !rational(&d.share_numerator, &d.share_denominator)
                })
            {
                return Err(Protocol);
            }
            Ok(Leaderboard::Deployments(page))
        }
    }
}
