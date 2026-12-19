use super::{
    operator_network::{leaderboard_row, status},
    operator_registry::OperatorRegistry,
};
use crate::domain::registry::{Action, ClaimStatus, Network, registry_leaderboard::Row};
use axum::http::StatusCode;
use mongodb::bson::{Document, doc};
use myscoutee_base::domain::chat::mapper::chat::{nullable, text};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
pub(super) const ID: &str = "deployment-operator-claim";
pub(super) const COLLECTION: &str = "operatorClaimSubmissionSnapshots";
const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;
const BAD: StatusCode = StatusCode::BAD_GATEWAY;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaimRequest {
    legal_name: String,
    registration_number: String,
    jurisdiction: String,
    registered_address: String,
    website: String,
    verification_contact_name: String,
    verification_contact_role: String,
    verification_contact_email: String,
    authority_attested: bool,
}
impl OperatorRegistry<'_> {
    async fn load_submission(
        &self,
        n: &Network,
        v: &ClaimStatus,
    ) -> Result<Option<Value>, StatusCode> {
        if !v.claimed
            || v.group.is_empty()
            || v.submitted_at.is_empty()
            || v.capability != "AVAILABLE"
        {
            return Ok(None);
        }
        let Some(d) = self
            .db
            .collection::<Document>(COLLECTION)
            .find_one(doc! {"_id":ID})
            .await
            .map_err(|_| STORAGE)?
        else {
            return Ok(None);
        };
        if d.get_i32("schemaVersion").ok() != Some(1) && d.get_i64("schemaVersion").ok() != Some(1)
        {
            return Err(StatusCode::INTERNAL_SERVER_ERROR);
        }
        if text(&d, "registryScope") != n.scope()
            || text(&d, "deploymentId") != n.deployment_id()
            || text(&d, "operatorGroupId") != v.group
            || text(&d, "submittedAt") != v.submitted_at
        {
            return Ok(None);
        }
        Ok(Some(
            json!({"legalName":d.get("legalName"),"registrationNumber":d.get("registrationNumber"),"jurisdiction":d.get("jurisdiction"),"registeredAddress":d.get("registeredAddress"),"website":d.get("website"),"verificationContactName":d.get("verificationContactName"),"verificationContactRole":d.get("verificationContactRole"),"verificationContactEmail":d.get("verificationContactEmail"),"authorityAttested":d.get("authorityAttested")}),
        ))
    }
    fn status_dto(&self, v: &ClaimStatus, row: Option<&Row>) -> Value {
        let (num, den) = row
            .filter(|_| v.claimed)
            .map(|r| (r.share_numerator.as_str(), r.share_denominator.as_str()))
            .unwrap_or(("0", "1"));
        let percent =
            num.parse::<f64>().unwrap_or_default() / den.parse::<f64>().unwrap_or(1.0) * 100.0;
        json!({"claimed":v.claimed,"claimedAt":nullable(&v.claimed_at),"claimantUserId":v.claimed.then_some(self.actor),"claimantName":nullable(&v.name),"claimantAvatarUrl":nullable(&v.avatar),"operatorGroupId":nullable(&v.group),"activeLinkId":nullable(&v.link),"sharePercent":percent,"shareNumerator":num,"shareDenominator":den,"verificationCapability":v.capability,"verificationUnavailableReason":nullable(&v.reason),"verificationStatus":v.status,"verificationSubmittedAt":nullable(&v.submitted_at),"legalName":nullable(&v.legal_name),"eligibilityStatus":nullable(&v.eligibility)})
    }
    pub async fn claim_overview(&self) -> Result<Value, StatusCode> {
        let n = self.network().await?;
        let v = n.claim_status().await.map_err(status)?;
        let submission = self.load_submission(&n, &v).await?;
        let row = if v.claimed && !v.group.is_empty() {
            n.claimed_rows(&v.group, "").await.ok().and_then(|p| p.0)
        } else {
            None
        };
        Ok(json!({"status":self.status_dto(&v,row.as_ref()),"submission":submission}))
    }
    pub async fn claim_mutation(
        &self,
        request: Option<ClaimRequest>,
        token: &str,
        key: &str,
        avatar: &str,
    ) -> Result<Value, StatusCode> {
        let n = self.network().await?;
        let mut previous = String::new();
        let mut action = if let Some(ref req) = request {
            Action {
                action: "claim".into(),
                operator_avatar_url: avatar.into(),
                legal_name: req.legal_name.clone(),
                registration_number: req.registration_number.clone(),
                jurisdiction: req.jurisdiction.clone(),
                registered_address: req.registered_address.clone(),
                website: req.website.clone(),
                verification_contact_name: req.verification_contact_name.clone(),
                verification_contact_role: req.verification_contact_role.clone(),
                verification_contact_email: req.verification_contact_email.clone(),
                authority_attested: req.authority_attested,
                ..Default::default()
            }
        } else {
            let before = n.claim_status().await.map_err(status)?;
            if before.capability != "AVAILABLE" {
                return Err(BAD);
            }
            if before.claimed {
                previous = before.group
            }
            Action {
                action: "redeem-client-token".into(),
                client_token: token.into(),
                ..Default::default()
            }
        };
        action.idempotency_key = key.into();
        n.apply(action).await.map_err(status)?;
        let v = n.claim_status().await.map_err(status)?;
        if v.capability != "AVAILABLE" || v.group.is_empty() {
            return Err(BAD);
        }
        let (row, old) = n.claimed_rows(&v.group, &previous).await.map_err(status)?;
        let current = row.ok_or(BAD)?;
        let mut upserts = vec![leaderboard_row(&current)];
        let mut removed = vec![n.deployment_id()];
        let mut delta = 0;
        let submission = if let Some(req) = request {
            let doc = doc! {"_id":ID,"schemaVersion":1,"registryScope":n.scope(),"deploymentId":n.deployment_id(),"operatorGroupId":&v.group,"submittedAt":&v.submitted_at,"submittedBy":self.actor,
             "legalName":&req.legal_name,
            "registrationNumber":&req.registration_number,
            "jurisdiction":&req.jurisdiction,
            "registeredAddress":&req.registered_address,
            "website":&req.website,
            "verificationContactName":&req.verification_contact_name,
            "verificationContactRole":&req.verification_contact_role,
            "verificationContactEmail":&req.verification_contact_email,
            "authorityAttested":req.authority_attested};
            self.db
                .collection::<Document>(COLLECTION)
                .replace_one(doc! {"_id":ID}, doc)
                .upsert(true)
                .await
                .map_err(|_| STORAGE)?;
            Some(json!(req))
        } else {
            if previous == v.group {
                removed.clear()
            } else if let Some(old) = old {
                upserts.push(leaderboard_row(&old));
                removed.clear()
            } else {
                if !previous.is_empty() {
                    removed[0] = &previous
                }
                delta = -1
            }
            self.load_submission(&n, &v).await?
        };
        Ok(
            json!({"status":self.status_dto(&v,Some(&current)),"submission":submission,"leaderboardEntry":upserts[0],"leaderboardUpserts":upserts,"removedLeaderboardEntryIds":removed,"leaderboardTotalDelta":delta}),
        )
    }
}
