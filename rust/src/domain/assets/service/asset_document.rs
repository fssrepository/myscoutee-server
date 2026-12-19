use super::{
    asset_lifecycle_work::update_asset_snapshot,
    asset_requests::{deduplicate_requests, deleted_request, request_kind},
    asset_status::score_asset_patch,
    asset_tickets::{optional, text},
    assets::request_booking,
};
use crate::{common::dto::shared_dtos as shared, domain::assets::dto::assets_dtos::AssetWrite};
use axum::http::StatusCode;
use mongodb::{
    Database,
    bson::{self, Bson, Document, doc, oid::ObjectId},
    error::{ErrorKind, WriteFailure},
};
use myscoutee_base::{
    common::{distinct_ids, first_non_blank, iso},
    domain::accounts::profile_strings,
};
use time::OffsetDateTime;
use uuid::Uuid;
const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;

pub(crate) fn valid_asset_type(kind: &str) -> bool {
    matches!(kind, "Transport" | "Accommodation" | "Supplies")
}

pub(super) fn input_text(value: &Option<String>) -> &str {
    value.as_deref().unwrap_or_default().trim()
}

fn asset_policies(q: &AssetWrite) -> Vec<Document> {
    q.policies.iter().flatten().flatten().filter_map(|p|{
  let (id,title,description)=(input_text(&p.id),input_text(&p.title),input_text(&p.description));
  if id.is_empty()&&title.is_empty()&&description.is_empty(){return None}
  let key=optional(id).map(str::to_owned).unwrap_or_else(||Uuid::new_v4().to_string());
  Some(doc!{"_id":key,"title":title,"description":description,"required":p.required.unwrap_or(true)})
 }).collect()
}

fn booking_document(b: &shared::AssetRequestBooking) -> Result<Option<Document>, StatusCode> {
    let raw = bson::to_document(b).map_err(|_| StatusCode::BAD_REQUEST)?;
    let booking = request_booking(&raw);
    let row: Document = bson::to_document(&booking)
        .map_err(|_| STORAGE)?
        .into_iter()
        .filter(|(_, val)| !matches!(val, Bson::Null))
        .collect();
    if row.len() == 1 && booking.accepted_policy_ids.is_empty() {
        return Ok(None);
    }
    Ok(Some(row))
}

pub(super) fn normalized_requests<'a>(
    rows: impl IntoIterator<Item = &'a shared::AssetMemberRequest>,
) -> Result<Vec<Document>, StatusCode> {
    let mut requests = vec![];
    for r in rows {
        let id = input_text(&r.id);
        if id.is_empty() {
            continue;
        }
        let mut row = doc! {"_id":id,"userId":optional(input_text(&r.user_id)),"name":r.name.trim(),"initials":r.initials.trim(),
        "gender":if r.gender.trim()=="woman"{"woman"}else{"man"},"status":r.status.trim(),"note":r.note.trim(),
        "requestKind":request_kind(r.request_kind.trim()),"requestedAtIso":optional(input_text(&r.requested_at_iso))};
        if deleted_request(&row) {
            row.insert("status", "deleted");
        } else if text(&row, "status") != "accepted" {
            row.insert("status", "pending");
        }
        if let Some(b) = &r.booking
            && let Some(booking) = booking_document(b)?
        {
            row.insert("booking", booking);
        }
        requests.push(row);
    }
    Ok(deduplicate_requests(requests))
}

// Card writes preserve the editor-only fields of existing assets.
pub(super) async fn asset_document(
    db: &Database,
    owner: &str,
    profile: Option<&Document>,
    current: &Document,
    q: &AssetWrite,
    full: bool,
) -> Result<Option<Document>, StatusCode> {
    let (id, kind) = (input_text(&q.id), input_text(&q.r#type));
    if owner.is_empty() || id.is_empty() || !valid_asset_type(kind) {
        return Ok(None);
    }
    let now = iso(OffsetDateTime::now_utc());
    let capacity = q.capacity_total.unwrap_or_default().max(1);
    let quantity = q
        .quantity
        .unwrap_or(if kind == "Supplies" { capacity } else { 1 })
        .max(0);
    let visibility = match input_text(&q.visibility) {
        s @ ("Friends only" | "Invitation only") => s,
        _ => "Public",
    };
    let sync_key = optional(text(current, "syncKey"))
        .map(str::to_owned)
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    let requests = normalized_requests(q.requests.iter().flatten().flatten())?;
    let mut patch = doc! {"assetId":id,"type":kind,"ownerUserId":owner,"workspaceGroupId":profile.and_then(|p|optional(text(p,"workspaceGroupId"))),"syncKey":sync_key,
    "title":input_text(&q.title),"subtitle":input_text(&q.subtitle),"category":input_text(&q.category),"city":input_text(&q.city),
    "capacityTotal":capacity,"quantity":quantity,"imageUrl":input_text(&q.image_url),"visibility":visibility,"requests":requests,
    "createdDate":first_non_blank([text(current,"createdDate"),&now]),"createdUser":text(current,"createdUser"),"updatedUser":owner,"updatedDate":&now};
    if current.is_empty() {
        patch.insert("status", "A");
        patch.insert("createdUser", owner);
    }
    if full {
        patch.insert("details", input_text(&q.details));
        patch.insert("sourceLink", input_text(&q.source_link));
        patch.insert(
            "routes",
            distinct_ids(q.routes.iter().flatten().filter_map(|x| x.as_deref())),
        );
        patch.insert("policiesEnabled", q.policies_enabled.unwrap_or(false));
        patch.insert("policies", asset_policies(q));
        patch.insert(
            "pricing",
            bson::to_bson(&q.pricing).map_err(|_| StatusCode::BAD_REQUEST)?,
        );
    } else if current.is_empty() {
        patch.insert("details", input_text(&q.description));
        patch.insert("sourceLink", "");
        patch.insert("routes", Bson::Array(vec![]));
        patch.insert("policiesEnabled", q.policies_enabled.unwrap_or(false));
        patch.insert("policies", Bson::Array(vec![]));
    } else {
        patch.insert("details", text(current, "details"));
        patch.insert("sourceLink", text(current, "sourceLink"));
        patch.insert(
            "routes",
            distinct_ids(
                profile_strings(current, "routes")
                    .iter()
                    .map(String::as_str),
            ),
        );
        patch.insert(
            "policiesEnabled",
            current.get_bool("policiesEnabled") == Ok(true),
        );
    }
    score_asset_patch(db, current, &mut patch, profile)
        .await
        .map_err(|_| STORAGE)?;
    Ok(Some(patch))
}

pub(super) async fn persist_asset(
    db: &Database,
    current: &Document,
    mut patch: Document,
) -> Result<Document, StatusCode> {
    if current.is_empty() {
        patch.insert("_id", ObjectId::new());
        patch.insert("version", 0_i64);
        db.collection::<Document>("assets").insert_one(&patch).await.map_err(|err|{
   if matches!(err.kind.as_ref(),ErrorKind::Write(WriteFailure::WriteError(e)) if e.code==11000){StatusCode::CONFLICT}else{STORAGE}
  })?;
        Ok(patch)
    } else {
        update_asset_snapshot(db, current, patch, &[])
            .await
            .map_err(|_| STORAGE)?
            .ok_or(StatusCode::CONFLICT)
    }
}
