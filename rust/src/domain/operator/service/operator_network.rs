use super::operator_registry::OperatorRegistry;
use crate::domain::registry::{
    Network, NetworkError,
    registry_leaderboard::{Leaderboard, Row, Snapshot},
};
use axum::http::StatusCode;
use mongodb::bson::Document;
use myscoutee_base::domain::chat::mapper::chat::text;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct NetworkQuery {
    pub view: String,
    pub through_period: String,
    pub limit: Option<i32>,
    pub cursor: String,
}

pub(super) fn status(error: NetworkError) -> StatusCode {
    match error {
        NetworkError::Input => StatusCode::BAD_REQUEST,
        NetworkError::Local => StatusCode::INTERNAL_SERVER_ERROR,
        NetworkError::Remote(e) if matches!(e.status, 400 | 404 | 409 | 410 | 429 | 503) => {
            StatusCode::from_u16(e.status).unwrap()
        }
        _ => StatusCode::BAD_GATEWAY,
    }
}
pub(super) fn leaderboard_row(r: &Row) -> Value {
    json!({"rowId":r.row_id,
"view":r.view,
"groupId":r.group_id,
"label":r.label,
"avatarUrl":r.avatar_url,
"claimState":r.claim_state,
"eligibilityStatus":r.eligibility_status,
"deploymentCount":r.deployment_count,
"weightNumerator":r.weight_numerator,
"weightDenominator":r.weight_denominator,
"shareNumerator":r.share_numerator,
"shareDenominator":r.share_denominator})
}
fn snapshot(v: &Snapshot) -> Value {
    json!({"snapshotId":v.snapshot_id,
"formulaVersion":v.formula_version,
"rulesetVersion":v.ruleset_version,
"throughPeriod":v.through_period,
"throughLedgerIndex":v.through_ledger_index,
"throughAuditIndex":v.through_audit_index,
"throughReviewIndex":v.through_review_index,
"throughEligibilityIndex":v.through_eligibility_index,
"throughTransferEventIndex":v.through_transfer_event_index,
"ledgerHeadHash":v.ledger_head_hash,
"auditHeadHash":v.audit_head_hash,
"reviewHeadHash":v.review_head_hash,
"eligibilityHeadHash":v.eligibility_head_hash,
"transferEventHeadHash":v.transfer_event_head_hash,
"founderUnitsNumerator":v.founder_units_numerator,
"founderUnitsDenominator":v.founder_units_denominator,
"founderShareNumerator":v.founder_share_numerator,
"founderShareDenominator":v.founder_share_denominator,
"measuredWeightNumerator":v.measured_weight_numerator,
"measuredWeightDenominator":v.measured_weight_denominator,
"claimedWeightNumerator":v.claimed_weight_numerator,
"claimedWeightDenominator":v.claimed_weight_denominator,
"createdAt":v.created_at,
"snapshotHash":v.snapshot_hash})
}
impl OperatorRegistry<'_> {
    pub(super) async fn network_for(
        &self,
        row: &Document,
        disconnect: bool,
    ) -> Result<Network, StatusCode> {
        let conflict = StatusCode::CONFLICT;
        let selected = row.get_document("selection").map_err(|_| conflict)?;
        let deployment = text(
            row.get_document("enrollment").map_err(|_| conflict)?,
            "deploymentCode",
        );
        if !disconnect
            && (!row.get_bool("enabled").unwrap_or(false) || text(row, "lifecycle") != "REGISTERED")
            || deployment.is_empty()
            || !self.config.outbound_allowed
        {
            return Err(conflict);
        }
        let (base, scope) = self
            .target(text(selected, "baseUrl"), text(selected, "registryScope"))
            .map_err(|_| conflict)?;
        if scope.is_empty() {
            return Err(conflict);
        }
        let c = self.runtime(
            &base,
            &scope,
            text(selected, "registryPublicKeyFingerprint"),
            false,
        );
        Network::open(c, deployment.to_owned())
            .await
            .map_err(status)
    }
    pub(super) async fn network(&self) -> Result<Network, StatusCode> {
        self.network_for(&self.load().await?, false).await
    }
    pub async fn leaderboard(&self, group: &str, q: NetworkQuery) -> Result<Value, StatusCode> {
        let network = self.network().await?;
        let page = network
            .leaderboard(
                &q.view,
                group,
                q.through_period.trim(),
                q.limit,
                q.cursor.trim(),
            )
            .await
            .map_err(status)?;
        Ok(match page {
            Leaderboard::Rows(page) => {
                let items: Vec<_> = page.items.iter().map(leaderboard_row).collect();
                json!({"snapshot":snapshot(&page.snapshot),"view":page.view,"items":items,"nextCursor":page.next_cursor})
            }
            Leaderboard::Deployments(page) => {
                let items: Vec<_> = page
                    .items
                    .into_iter()
                    .map(|d| {
                        json!({"deploymentId":d.deployment_id,
"groupId":d.group_id,
"claimState":d.claim_state,
"eligibilityStatus":d.eligibility_status,
"membershipState":d.membership_state,
"weightNumerator":d.weight_numerator,
"weightDenominator":d.weight_denominator,
"shareNumerator":d.share_numerator,
"shareDenominator":d.share_denominator})
                    })
                    .collect();
                json!({"snapshot":snapshot(&page.snapshot),"groupId":page.group_id,"items":items,"nextCursor":page.next_cursor})
            }
        })
    }
}

impl OperatorRegistry<'_> {
    pub async fn apply_action(
        &self,
        q: crate::domain::registry::Action,
    ) -> Result<Value, StatusCode> {
        let out = self.network().await?.apply(q).await.map_err(status)?;
        let r = out.receipt;
        Ok(
            json!({"duplicate":out.duplicate,"idempotencyKey":out.idempotency_key,"clientToken":out.client_token,"receipt":{
 "auditIndex":r.audit_index,
"auditHash":r.audit_hash,
"previousAuditHash":r.previous_audit_hash,
"actionId":r.action_id,
"deploymentId":r.deployment_id,
"subjectDeploymentId":r.subject_deployment_id,
"relatedDeploymentId":(!r.related_deployment_id.is_empty()).then_some(r.related_deployment_id),
"action":r.action,
"acceptedAt":r.accepted_at,
"claimState":(!r.claim_state.is_empty()).then_some(r.claim_state),
"groupId":(!r.group_id.is_empty()).then_some(r.group_id),
"linkId":(!r.link_id.is_empty()).then_some(r.link_id),
"tokenId":(!r.token_id.is_empty()).then_some(r.token_id),
"sourceClaimActionId":(!r.source_claim_action_id.is_empty()).then_some(r.source_claim_action_id),
"sourcePrivateRecordHash":(!r.source_private_record_hash.is_empty()).then_some(r.source_private_record_hash),
"tokenExpiresAt":(!r.token_expires_at.is_empty()).then_some(r.token_expires_at)}}),
        )
    }
}

impl OperatorRegistry<'_> {
    pub async fn announcements(
        &self,
        q: crate::domain::registry::registry_announcements::AnnouncementQuery,
    ) -> Result<Value, StatusCode> {
        let page = self
            .network()
            .await?
            .announcements(q)
            .await
            .map_err(status)?;
        Ok(
            json!({"snapshot":page.snapshot,"items":page.items,"nextCursor":(!page.next_cursor.is_empty()).then_some(page.next_cursor)}),
        )
    }
}
