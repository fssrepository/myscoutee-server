use crate::domain::events::dto::events_dtos::CheckoutRequest;
use crate::domain::payments::repository::event_checkout_basket_items::{
    ACTIVE, DISPLAY, ITEMS, RESERVED, basket_filter, basket_order,
};
use crate::domain::{
    events::dto::events_dtos::CheckoutStateChange, platform::service::job_group_scope::job_group,
};
use crate::domain::{
    events::dto::events_dtos::{CheckoutBasket, CheckoutBasketItem, PricingSummaryRow},
    payments::api::service_slot_pricing::{money, price_key},
};
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
    error::Result,
};
use myscoutee_base::common::first_non_blank;
use myscoutee_base::{
    common::distinct_ids,
    domain::accounts::{count, profile_strings},
};
use myscoutee_base::{common::iso, domain::notifications::service::adjust_pending_count};
use std::collections::HashMap;
use time::OffsetDateTime;

pub(super) fn text<'a>(row: &'a Document, key: &str) -> &'a str {
    row.get_str(key).unwrap_or_default().trim()
}
pub(super) fn stored_amount(row: &Document, key: &str) -> Option<f64> {
    match row.get(key)? {
        Bson::Double(n) => Some(*n),
        Bson::Int32(n) => Some((*n).into()),
        Bson::Int64(n) => Some(*n as f64),
        _ => None,
    }
}
fn basket_item(row: &Document) -> Option<CheckoutBasketItem> {
    let field = |k| text(row, k).to_owned();
    let id = match text(row, "itemId") {
        "" => row
            .get_object_id("_id")
            .map(|key| key.to_hex())
            .unwrap_or_else(|_| field("_id")),
        value => value.to_owned(),
    };
    let label = field("label");
    let source_id = field("sourceId");
    if id.is_empty() || label.is_empty() || source_id.is_empty() {
        return None;
    }
    let result_state = checkout_result(text(row, "resultState")).to_owned();
    let pricing_summary_rows = row
        .get_array("pricingSummaryRows")
        .into_iter()
        .flatten()
        .filter_map(Bson::as_document)
        .map(|r| PricingSummaryRow {
            key: text(r, "key").into(),
            label: text(r, "label").into(),
            detail: r.get_str("detail").ok().map(str::to_owned),
            amount: stored_amount(r, "amount"),
            currency: text(r, "currency").into(),
            multiplier: count(r, "multiplier") as i32,
        })
        .collect();
    Some(CheckoutBasketItem {
        id,
        label,
        source_id,
        kind: match text(row, "kind") {
            "" => "event",
            v => v,
        }
        .into(),
        slot_source_id: field("slotSourceId"),
        slot_template_id: field("slotTemplateId"),
        selected_date_key: field("selectedDateKey"),
        sub_event_id: field("subEventId"),
        resource_type: field("resourceType"),
        detail: field("detail"),
        amount: stored_amount(row, "amount").unwrap_or_default(),
        currency: match text(row, "currency") {
            "" => "USD",
            v => v,
        }
        .into(),
        quantity: count(row, "quantity").max(1) as i32,
        status: field("status"),
        result_state,
        pricing_summary_rows,
        checkout_session_id: field("checkoutSessionId"),
        created_at_iso: field("createdAtIso"),
        updated_at_iso: field("updatedAtIso"),
        expires_at_iso: field("expiresAtIso"),
    })
}

// The key includes the unmultiplied price. A label-only row must not become a zero charge.
fn aggregate_pricing_rows(items: &[CheckoutBasketItem]) -> Vec<PricingSummaryRow> {
    let mut rows = Vec::new();
    let mut index = HashMap::new();
    for item in items {
        for row in &item.pricing_summary_rows {
            if row.label.is_empty() {
                continue;
            }
            let detail = row.detail.as_deref().unwrap_or_default().trim();
            let unit = row.amount.map(price_key).unwrap_or_else(|| "none".into());
            let currency = if row.currency.is_empty() {
                &item.currency
            } else {
                &row.currency
            };
            let name = if row.key.is_empty() {
                &row.label
            } else {
                &row.key
            };
            let key = format!("{name}::{detail}::{unit}::{currency}");
            let i = *index.entry(key.clone()).or_insert_with(|| {
                rows.push(PricingSummaryRow {
                    key,
                    label: row.label.clone(),
                    detail: (!detail.is_empty()).then(|| detail.to_owned()),
                    amount: None,
                    currency: currency.clone(),
                    multiplier: 0,
                });
                rows.len() - 1
            });
            let multiplier = row.multiplier.max(1);
            let group = &mut rows[i];
            group.multiplier += multiplier;
            if let Some(price) = row.amount {
                group.amount = Some(money(
                    group.amount.unwrap_or_default() + price * f64::from(multiplier),
                ))
            }
        }
    }
    rows
}

pub async fn load_basket(db: &Database, uid: &str, source: &str) -> Result<Option<CheckoutBasket>> {
    let (uid, source) = (uid.trim(), source.trim());
    if uid.is_empty() || source.is_empty() {
        return Ok(None);
    }
    let mut filter = basket_filter(source, &DISPLAY);
    filter.insert("userId", uid);
    let mut rows = db
        .collection::<Document>(ITEMS)
        .find(filter)
        .sort(basket_order())
        .await?;
    let mut codes = vec![];
    let mut items = vec![];
    while let Some(row) = rows.try_next().await? {
        codes.extend(
            profile_strings(&row, "appliedPromoCodes")
                .into_iter()
                .map(|s| s.to_uppercase()),
        );
        if let Some(item) = basket_item(&row) {
            items.push(item)
        }
    }
    if items.is_empty() {
        return Ok(None);
    }
    let currency = items[0].currency.clone();
    let status = ACTIVE
        .into_iter()
        .rev()
        .find(|&status| items.iter().any(|item| item.status == status))
        .unwrap_or("draft");
    let line_items: Vec<_> = items
        .iter()
        .map(super::event_checkout_pricing::checkout_line)
        .collect();
    let first = |field: fn(&CheckoutBasketItem) -> &String| {
        items.iter().map(field).find(|s| !s.is_empty()).cloned()
    };
    Ok(Some(CheckoutBasket {
        user_id: uid.into(),
        source_id: source.into(),
        status: status.into(),
        pricing_summary_rows: aggregate_pricing_rows(&items),
        total_amount: money(line_items.iter().map(|line| line.amount).sum()),
        currency,
        slot_source_id: first(|i| &i.slot_source_id),
        selected_date_key: first(|i| &i.selected_date_key),
        checkout_session_id: first(|i| &i.checkout_session_id),
        expires_at_iso: first(|i| &i.expires_at_iso),
        applied_promo_codes: distinct_ids(codes.iter().map(String::as_str)),
        items,
        line_items,
    }))
}

pub(super) const PURGE: &str = "event-checkout-basket-purge";

fn checkout_status(value: &str) -> &str {
    match value.trim() {
        v @ ("confirmed" | "waiting" | "approval-pending" | "approved" | "pay" | "cancelled"
        | "rejected") => v,
        _ => "draft",
    }
}
fn checkout_result(value: &str) -> &str {
    match value.trim() {
        v @ ("deleted" | "succeeded" | "failed") => v,
        _ => "pending",
    }
}

pub(super) async fn change_tracked(
    db: &Database,
    group: Option<&str>,
    filter: Document,
    fields: Document,
    track: bool,
) -> Result<i32> {
    let c = db.collection::<Document>(ITEMS);
    let mut counted = filter.clone();
    if track {
        counted.insert("expiresAtIso", doc! {"$exists":true,"$nin":["",null]});
        counted.insert("pendingCounterTracked", doc! {"$ne":true});
    } else {
        counted.insert("pendingCounterTracked", true);
    }
    let mut flags = fields.clone();
    flags.insert("pendingCounterTracked", track);
    let result = c.update_many(counted, doc! {"$set":flags}).await?;
    let delta = result.modified_count.min(i32::MAX as u64) as i32;
    adjust_pending_count(
        db,
        group,
        PURGE,
        if track { delta } else { -delta },
        "admin.jobs.table.affected",
    )
    .await?;
    let remaining = c.update_many(filter, doc! {"$set":fields}).await?;
    Ok((result.modified_count + remaining.modified_count).min(i32::MAX as u64) as i32)
}

pub async fn update_basket_state(
    db: &Database,
    user: &Document,
    req: &CheckoutStateChange,
) -> Result<Option<CheckoutBasket>> {
    let uid = text(user, "userId");
    let source = req.source_id.as_deref().unwrap_or_default().trim();
    if uid.is_empty() || source.is_empty() {
        return Ok(None);
    }
    let group = job_group(db, user).await?;
    let state = checkout_status(req.checkout_state.as_deref().unwrap_or_default());
    let result = checkout_result(req.result_state.as_deref().unwrap_or_default());
    let active = ACTIVE.contains(&state) && RESERVED.contains(&result);
    let mut fields = doc! {"status":state,"resultState":result,"reservationActive":active,"updatedAtIso":iso(OffsetDateTime::now_utc())};
    if let Some(session) = req
        .checkout_session_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        fields.insert("checkoutSessionId", session);
    }
    let mut filter = basket_filter(source, &DISPLAY);
    filter.insert("userId", uid);
    change_tracked(db, group, filter, fields, active && state != "pay").await?;
    load_basket(db, uid, source).await
}

pub async fn save_basket(
    db: &Database,
    user: &Document,
    req: &CheckoutRequest,
) -> std::result::Result<Option<CheckoutBasket>, StatusCode> {
    const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;
    let uid = text(user, "userId");
    let source = req.source_id.trim();
    if uid.is_empty() {
        return Err(StatusCode::UNAUTHORIZED);
    }
    if source.is_empty() {
        return Ok(None);
    }
    let group = job_group(db, user).await.map_err(|_| STORAGE)?;
    let now = OffsetDateTime::now_utc();
    let at = iso(now);
    let state = checkout_status(&req.checkout_state);
    let items = req.basket_items.iter().flatten();
    let deadline = if items
        .clone()
        .any(|i| matches!(i.kind.as_str(), "event" | "sub_event"))
    {
        let due = super::event_checkout_pricing::checkout_deadline(db, user, req).await?;
        if state != "pay" && due <= OffsetDateTime::now_utc() {
            return Err(StatusCode::CONFLICT);
        }
        Some(iso(due))
    } else {
        None
    };
    let codes: Vec<_> = req
        .applied_promo_codes
        .iter()
        .flatten()
        .map(|code| code.trim().to_uppercase())
        .collect();
    let codes = distinct_ids(codes.iter().map(String::as_str));
    // Keep previous attempts for the payment audit. Only the current reservation holds a place.
    let mut filter = basket_filter(source, &DISPLAY);
    filter.insert("userId", uid);
    change_tracked(
        db,
        group,
        filter,
        doc! {"resultState":"deleted","reservationActive":false,"updatedAtIso":&at},
        false,
    )
    .await
    .map_err(|_| STORAGE)?;
    let default_expiry = iso(now + time::Duration::minutes(10));
    for item in items {
        let kind = item.kind.trim();
        let id = match item.id.trim() {
            "" => format!("{kind}:{source}"),
            v => v.to_owned(),
        };
        let status = match item.status.trim() {
            "" => state,
            v => checkout_status(v),
        };
        let result = checkout_result(&item.result_state);
        let active = ACTIVE.contains(&status) && RESERVED.contains(&result);
        let expires = deadline
            .as_deref()
            .or_else(|| first_non_blank([&*item.expires_at_iso]))
            .unwrap_or(&default_expiry);
        let track = active && status != "pay" && !expires.is_empty();
        let currency =
            first_non_blank([item.currency.as_str(), req.currency.as_str()]).unwrap_or("USD");
        let rows = mongodb::bson::to_bson(&item.pricing_summary_rows).map_err(|_| STORAGE)?;
        let row = doc! {
        "itemId":id,"userId":uid,"sourceId":source,"kind":if kind.is_empty(){"event"}else{kind},
        "slotSourceId":item.slot_source_id.trim(),"slotTemplateId":item.slot_template_id.trim(),
        "selectedDateKey":item.selected_date_key.trim(),"subEventId":item.sub_event_id.trim(),
        "resourceType":item.resource_type.trim(),"label":item.label.trim(),"detail":item.detail.trim(),
        "amount":money(item.amount),"currency":currency,"quantity":item.quantity.max(1),
        "status":status,"resultState":result,"reservationActive":active,"pendingCounterTracked":track,
        "pricingSummaryRows":rows,"appliedPromoCodes":codes.clone(),"checkoutSessionId":item.checkout_session_id.trim(),
        "updatedAtIso":&at,"expiresAtIso":expires,"createdAtIso":first_non_blank([item.created_at_iso.as_str()]).unwrap_or(&at),
        };
        db.collection::<Document>(ITEMS)
            .insert_one(row)
            .await
            .map_err(|e| {
                use mongodb::error::{ErrorKind, WriteFailure};
                match *e.kind {
                    ErrorKind::Write(WriteFailure::WriteError(ref err)) if err.code == 11000 => {
                        StatusCode::CONFLICT
                    }
                    ErrorKind::Command(ref err) if err.code == 11000 => StatusCode::CONFLICT,
                    _ => STORAGE,
                }
            })?;
        if track {
            adjust_pending_count(db, group, PURGE, 1, "admin.jobs.table.affected")
                .await
                .map_err(|_| STORAGE)?;
        }
    }
    load_basket(db, uid, source).await.map_err(|_| STORAGE)
}

// An expired draft must not be mistaken for an event with no checkout.
pub async fn approval_payment(
    db: &Database,
    uid: &str,
    source: &str,
    requested: &str,
    now: &str,
) -> Result<(bool, bool)> {
    let Some(basket) = load_basket(db, uid, source).await? else {
        let expired=db.collection::<Document>(ITEMS).find_one(doc!{"userId":uid,"sourceId":source,"resultState":"deleted","expiresAtIso":{"$gt":requested,"$lte":now}}).projection(doc!{"_id":1}).await?.is_some();
        return Ok((expired, false));
    };
    let expired = basket
        .expires_at_iso
        .as_deref()
        .map(|s| {
            myscoutee_base::common::parse_exact_instant(s)
                .ok_or_else(|| mongodb::error::Error::custom("invalid checkout expiry"))
        })
        .transpose()?
        .is_some_and(|due| due < OffsetDateTime::now_utc());
    Ok((
        expired,
        basket.total_amount > 0.0 && basket.checkout_session_id.is_none(),
    ))
}

pub async fn finalize_reservation(
    db: &Database,
    uid: &str,
    source: &str,
    unpaid: bool,
) -> Result<()> {
    finalize_basket_reservation(db, uid, source, unpaid, false).await
}
pub(super) async fn finalize_basket_reservation(
    db: &Database,
    uid: &str,
    source: &str,
    unpaid: bool,
    explicit_payment: bool,
) -> Result<()> {
    let mut user = db
        .collection::<Document>("users")
        .find_one(doc! {"userId":uid})
        .projection(doc! {"workspaceGroupId":1})
        .await?
        .unwrap_or_default();
    user.insert("userId", uid);
    if unpaid {
        update_basket_state(
            db,
            &user,
            &CheckoutStateChange {
                source_id: Some(source.into()),
                checkout_state: Some("approved".into()),
                result_state: Some("pending".into()),
                checkout_session_id: None,
            },
        )
        .await?;
        return Ok(());
    }
    let group = job_group(db, &user).await?;
    let filter = doc! {"userId":uid,"sourceId":source,"reservationActive":true};
    let fields = doc! {"status":"approved","resultState":"succeeded","reservationActive":false,"pendingCounterTracked":false,"updatedAtIso":iso(OffsetDateTime::now_utc())};
    change_tracked(db, group, filter, fields, false).await?;
    if !explicit_payment {
        super::payment::finalize_pending_event_join(db, &user, source).await?;
    }
    Ok(())
}

use crate::domain::events::dto::events_dtos::CheckoutReservations;
pub async fn active_reservations(db: &Database, source: &str) -> Result<CheckoutReservations> {
    let mut counts = CheckoutReservations::default();
    let mut cursor=db.collection::<Document>(ITEMS).find(basket_filter(source,&RESERVED))
 .sort(basket_order()).projection(doc!{"_id":0,"kind":1,"userId":1,"itemId":1,"slotSourceId":1,"subEventId":1,"quantity":1}).await?;
    let mut seen = std::collections::HashSet::new();
    while let Some(row) = cursor.try_next().await? {
        let kind = text(&row, "kind");
        let (key, target) = match kind {
            "event" => (text(&row, "slotSourceId"), &mut counts.slots),
            "sub_event" => (text(&row, "subEventId"), &mut counts.optional),
            _ => continue,
        };
        let item = match text(&row, "itemId") {
            "" => format!(
                "{}:{}:{}",
                kind,
                row.get_str("slotSourceId").unwrap_or("null"),
                row.get_str("subEventId").unwrap_or("null")
            ),
            id => id.to_owned(),
        };
        if seen.insert((kind.to_owned(), text(&row, "userId").to_owned(), item)) && !key.is_empty()
        {
            *target.entry(key.to_owned()).or_default() += count(&row, "quantity").max(1) as i32;
        }
    }
    Ok(counts)
}

pub async fn retire_cancelled_reservations(
    db: &Database,
    id: &str,
    participants: &[String],
) -> Result<()> {
    if participants.is_empty() {
        return Ok(());
    }
    let group = crate::domain::platform::service::job_group_scope::event_job_group(db, id).await?;
    let scope = doc! {"sourceId":id,"userId":{"$in":participants},"status":{"$in":ACTIVE.to_vec()},"resultState":{"$ne":"deleted"}};
    change_tracked(db,group,scope,doc!{"resultState":"deleted","reservationActive":false,"pendingCounterTracked":false,"updatedAtIso":iso(OffsetDateTime::now_utc())},false).await?;
    Ok(())
}

#[derive(Default)]
pub struct CheckoutCardStates {
    pub results: HashMap<String, String>,
    pub reasons: HashMap<String, String>,
}

pub async fn load_card_states(
    db: &Database,
    uid: &str,
    sources: &[String],
) -> Result<CheckoutCardStates> {
    let mut cards = CheckoutCardStates::default();
    if uid.is_empty() || sources.is_empty() {
        return Ok(cards);
    }
    let mut visible = DISPLAY.to_vec();
    visible.push("deleted");
    let mut q = basket_filter(doc! {"$in":sources}, &visible);
    q.insert("userId", uid);
    let mut rows = db
        .collection::<Document>(ITEMS)
        .find(q)
        .projection(doc! {"_id":0,"sourceId":1,"status":1,"resultState":1})
        .await?;
    while let Some(row) = rows.try_next().await? {
        let id = text(&row, "sourceId");
        if id.is_empty() {
            continue;
        }
        let state = cards
            .results
            .entry(id.to_owned())
            .or_insert_with(|| "deleted".to_owned());
        match text(&row, "resultState") {
            "deleted" => continue,
            "failed" => *state = "failed".into(),
            "succeeded" => {
                if state == "deleted" {
                    *state = "succeeded".into()
                }
            }
            _ => {
                if state != "failed" {
                    *state = "pending".into()
                }
            }
        }
        let reason = cards.reasons.get(id).map(String::as_str);
        match text(&row, "status") {
            "waiting" => {
                cards.reasons.insert(id.into(), "waitlist".into());
            }
            "approval-pending" if reason != Some("waitlist") => {
                cards.reasons.insert(id.into(), "approval".into());
            }
            "confirmed" | "approved" | "pay" if reason.is_none() => {
                cards.reasons.insert(id.into(), "payment".into());
            }
            _ => {}
        }
    }
    cards
        .reasons
        .retain(|id, _| cards.results[id] != "succeeded");
    Ok(cards)
}
