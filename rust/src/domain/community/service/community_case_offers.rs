use super::{
    case_participants::membership, community_access::document_id,
    community_case_counter_work::text, community_case_items::documents,
};
use crate::{
    common::dto::shared_dtos::PolicyItem,
    domain::{community::dto::case_details::Command, payments::api::currency::currency_digits},
};
use axum::http::StatusCode;
use mongodb::bson::{Document, doc};
use myscoutee_base::common::iso;
use std::collections::HashSet;
use time::OffsetDateTime;
use uuid::Uuid;
const BAD: StatusCode = StatusCode::BAD_REQUEST;

fn policies(items: Option<&[PolicyItem]>) -> Result<Vec<Document>, StatusCode> {
    let items = items.unwrap_or_default();
    if items.len() > 100 {
        return Err(BAD);
    }
    let mut seen = HashSet::new();
    fn valid(v: &Option<String>, limit: usize) -> Result<&str, StatusCode> {
        v.as_deref()
            .filter(|s| !s.trim().is_empty() && s.encode_utf16().count() <= limit)
            .ok_or(BAD)
    }
    items
        .iter()
        .map(|p| {
            let id = valid(&p.id, 100)?;
            if !seen.insert(id) {
                return Err(BAD);
            }
            let title = valid(&p.title, 120)?;
            let description = valid(&p.description, 4000)?;
            let required = p.required.ok_or(BAD)?;
            Ok(doc! {"id":id,"title":title,"description":description,"required":required})
        })
        .collect()
}

pub(super) fn apply(row: &mut Document, actor: &str, q: &Command) -> Result<(), StatusCode> {
    let manager = text(row, "ownerAccountId") == actor;
    let status = text(row, "status");
    let action = q.action.as_str();
    let mut offers = documents(row, "offers").cloned().collect::<Vec<_>>();
    let index = offers
        .iter()
        .position(|o| Some(document_id(o).as_str()) == q.offer_id.as_deref());
    if !matches!(action, "offer" | "edit-offer") {
        if !manager {
            return Err(StatusCode::FORBIDDEN);
        }
        let index = index
            .filter(|_| status != "trash")
            .ok_or(StatusCode::CONFLICT)?;
        let next = match action {
            "accept-offer" => "accepted",
            "reject-offer" => "rejected",
            _ => "pending",
        };
        offers[index].insert("status", next);
        row.insert("offers", offers);
        return Ok(());
    }
    let editing = action == "edit-offer";
    let own = documents(row, "support").find(|s| {
        text(s, "accountId") == actor
            && text(s, "status") == "accepted"
            && membership(row, actor).0 == Some("accepted")
    });
    if (editing && !manager) || (!editing && own.is_none()) {
        return Err(StatusCode::FORBIDDEN);
    }
    if (editing && index.is_none()) || !matches!(status, "open" | "in-progress") {
        return Err(StatusCode::CONFLICT);
    }
    let amount = q
        .amount
        .filter(|n| n.is_finite() && (0.0..=100000000.0).contains(n))
        .ok_or(BAD)?;
    let note = q
        .note
        .as_deref()
        .filter(|s| s.encode_utf16().count() <= 4000)
        .ok_or(BAD)?;
    let currency = q
        .currency
        .as_deref()
        .filter(|s| currency_digits(s).is_some())
        .ok_or(BAD)?;
    if [&q.work_policy, &q.refund_policy]
        .into_iter()
        .flatten()
        .any(|s| s.encode_utf16().count() > 4000)
    {
        return Err(BAD);
    }
    let work = policies(q.work_policies.as_deref())?;
    let refund = policies(q.refund_policies.as_deref())?;
    let offer = if editing {
        &mut offers[index.ok_or(StatusCode::CONFLICT)?]
    } else {
        let service = own.and_then(|s| s.get_str("serviceId").ok());
        offers.push(doc!{"_id":Uuid::new_v4().to_string(),"providerAccountId":actor,"serviceId":service,"createdAtIso":iso(OffsetDateTime::now_utc()),"status":"pending"});
        offers.last_mut().ok_or(BAD)?
    };
    offer.insert("amount", amount);
    offer.insert("currency", currency);
    offer.insert("note", note);
    offer.insert("workPolicy", q.work_policy.as_deref());
    offer.insert("refundPolicy", q.refund_policy.as_deref());
    offer.insert("workPolicies", work);
    offer.insert("refundPolicies", refund);
    row.insert("offers", offers);
    Ok(())
}
