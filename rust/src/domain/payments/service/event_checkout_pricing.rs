use super::event_checkout_basket::text;
use crate::domain::events::{
    dto::events_dtos::CheckoutRequest,
    service::{event_ownership::stored_status, event_slot_read_model::generated_slot},
};
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
};
use myscoutee_base::{common::sortable_date, domain::accounts::count};
use std::collections::BTreeSet;
use time::OffsetDateTime;

async fn checkout_events(db: &Database, id: &str) -> Result<Vec<Document>, StatusCode> {
    db.collection::<Document>("events").find(doc!{"sourceId":id}).projection(doc!{
 "sourceId":1,"workspaceGroupId":1,"parentEventId":1,"ownerUserId":1,"creatorUserId":1,"generated":1,"eventType":1,"status":1,
 "cancelledAtIso":1,"slotTemplates":1,"subEventDefinitions":1,"pricing":1,"upcomingSlots":1,"paymentDeadlineEnabled":1,"paymentDeadlineHours":1,"startAtIso":1,"endAtIso":1,
 "slotTemplateId":1,"title":1,"timeframe":1,"capacityTotal":1,"pendingMembers":1,"acceptedMembers":1,
 }).await.map_err(|_|StatusCode::SERVICE_UNAVAILABLE)?.try_collect().await.map_err(|_|StatusCode::SERVICE_UNAVAILABLE)
}

async fn checkout_parent(db: &Database, id: &str) -> Result<Document, StatusCode> {
    let mut id = id.to_owned();
    for depth in 0..2 {
        let mut rows = checkout_events(db, &id).await?;
        let score = |r: &Document| {
            (
                r.get_document("pricing").is_ok(),
                !text(r, "ownerUserId").is_empty()
                    && text(r, "ownerUserId") == text(r, "creatorUserId"),
                stored_status(r) == "A",
            )
        };
        if let Some((i, _)) = rows
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, r)| !generated_slot(r))
            .max_by_key(|(_, r)| score(r))
        {
            return Ok(rows.swap_remove(i));
        }
        if depth != 0 || rows.is_empty() {
            break;
        }
        id = text(&rows[0], "parentEventId").to_owned();
        if id.is_empty() {
            return Ok(rows.swap_remove(0));
        }
    }
    Err(StatusCode::NOT_FOUND)
}

async fn checkout_slot(
    db: &Database,
    parent: &Document,
    id: &str,
) -> Result<Option<Document>, StatusCode> {
    if id.is_empty() {
        return Ok(None);
    }
    if let Some(slot) = parent
        .get_array("upcomingSlots")
        .into_iter()
        .flatten()
        .filter_map(Bson::as_document)
        .find(|s| text(s, "id") == id)
    {
        return Ok(Some(slot.clone()));
    }
    let mut slot = checkout_events(db, id)
        .await?
        .into_iter()
        .find(generated_slot)
        .filter(|s| text(s, "parentEventId") == text(parent, "sourceId"))
        .ok_or(StatusCode::UNPROCESSABLE_ENTITY)?;
    slot.insert("id", id);
    for key in ["title", "timeframe", "startAtIso", "endAtIso"] {
        if text(&slot, key).is_empty() {
            slot.insert(key, text(parent, key));
        }
    }
    Ok(Some(slot))
}

pub(super) async fn checkout_deadline(
    db: &Database,
    user: &Document,
    req: &CheckoutRequest,
) -> Result<OffsetDateTime, StatusCode> {
    let parent = checkout_parent(db, req.source_id.trim()).await?;
    if text(&parent, "workspaceGroupId") != text(user, "workspaceGroupId") {
        return Err(StatusCode::NOT_FOUND);
    }
    let mut ids: BTreeSet<_> = req
        .basket_items
        .iter()
        .flatten()
        .map(|item| match item.slot_source_id.trim() {
            "" => req.slot_source_id.trim(),
            v => v,
        })
        .collect();
    if ids.is_empty() {
        ids.insert("");
    }
    let mut earliest = i64::MAX;
    for id in ids {
        let slot = checkout_slot(db, &parent, id).await?;
        let at = sortable_date(text(slot.as_ref().unwrap_or(&parent), "startAtIso"));
        if at <= 0 {
            return Err(StatusCode::UNPROCESSABLE_ENTITY);
        }
        earliest = earliest.min(at)
    }
    let lead = if parent
        .get_document("pricing")
        .is_ok_and(|p| p.get_bool("enabled") != Ok(false))
        && parent.get_bool("paymentDeadlineEnabled") != Ok(false)
    {
        match parent.get("paymentDeadlineHours") {
            None | Some(Bson::Null) => 4,
            _ => count(&parent, "paymentDeadlineHours"),
        }
    } else {
        0
    };
    OffsetDateTime::from_unix_timestamp_nanos(i128::from(earliest - lead * 3600000) * 1000000)
        .map_err(|_| StatusCode::UNPROCESSABLE_ENTITY)
}

use crate::{
    common::dto::shared_dtos::{PricingConfig, PricingPromoCode},
    domain::payments::api::service_slot_pricing::{pricing_adjustment, read_pricing},
};
use std::collections::HashMap;
pub const INVALID_PROMO_KEY: &str = "event.checkout.promo.invalid";
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PromoValidation {
    pub valid: bool,
    pub code: String,
    pub promo_code: Option<PricingPromoCode>,
    pub effect: Option<String>,
    pub message: Option<String>,
    pub message_key: Option<&'static str>,
}
fn configured_promos(cfg: Option<&PricingConfig>) -> HashMap<String, PricingPromoCode> {
    let mut codes = HashMap::new();
    let Some(audience) = cfg
        .filter(|c| c.enabled != Some(false))
        .and_then(|c| c.audience.as_ref())
        .filter(|a| a.enabled == Some(true))
    else {
        return codes;
    };
    for p in audience.promo_codes.iter().flatten() {
        let code = p.code.as_deref().unwrap_or_default().trim().to_uppercase();
        if code.is_empty() {
            continue;
        }
        codes
            .entry(code.clone())
            .or_insert_with(|| PricingPromoCode {
                id: p
                    .id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
                code: Some(code),
                action: p.action.clone(),
            });
    }
    codes
}
pub async fn validate_promo(
    db: &Database,
    user: &Document,
    source: &str,
    code: &str,
) -> Result<PromoValidation, StatusCode> {
    let source = source.trim();
    if source.is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let parent = checkout_parent(db, source).await?;
    if text(&parent, "workspaceGroupId") != text(user, "workspaceGroupId") {
        return Err(StatusCode::NOT_FOUND);
    }
    let cfg = read_pricing(&parent).map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let code = code.trim().to_uppercase();
    let promo_code = configured_promos(cfg.as_ref()).remove(&code);
    let effect = promo_code
        .as_ref()
        .map(|p| pricing_adjustment(0., p.action.as_ref(), false).1);
    let valid = promo_code.is_some();
    Ok(PromoValidation {
        valid,
        code,
        promo_code,
        effect,
        message: None,
        message_key: (!valid).then_some(INVALID_PROMO_KEY),
    })
}

use crate::domain::{
    events::{
        dto::events_dtos::{CheckoutBasketItem, CheckoutLineItem, PricingSummaryRow},
        service::member_directory::vip_pricing_offer,
    },
    payments::api::service_slot_pricing::{
        PricingSnapshot, SlotPricing, calculate_slot_pricing, money,
    },
};
use myscoutee_base::common::{distinct_ids, first_non_blank};

struct CheckoutQuote {
    item: CheckoutBasketItem,
    slot: Option<Document>,
}
struct QuoteContext<'a> {
    parent: &'a Document,
    state: &'a str,
    config: Option<&'a PricingConfig>,
    vip: bool,
    promos: Vec<&'a PricingPromoCode>,
    now: OffsetDateTime,
}

fn quote_slot<'a>(parent: &'a Document, slot: Option<&'a Document>) -> SlotPricing<'a> {
    let row = slot.unwrap_or(parent);
    SlotPricing {
        template: slot.map_or("", |s| text(s, "slotTemplateId")),
        starts_at: first_non_blank([text(row, "startAtIso"), text(parent, "startAtIso")])
            .unwrap_or_default(),
        capacity: count(row, "capacityTotal") as i32,
        accepted: count(row, "acceptedMembers") as i32,
        ..Default::default()
    }
}

impl QuoteContext<'_> {
    fn priced_item(
        &self,
        slot: Option<&Document>,
        mut item: CheckoutBasketItem,
        definition: Option<&Document>,
        p: PricingSnapshot,
    ) -> CheckoutBasketItem {
        item.source_id = text(self.parent, "sourceId").to_owned();
        item.slot_source_id = slot.map_or("", |s| text(s, "id")).to_owned();
        item.slot_template_id = slot.map_or("", |s| text(s, "slotTemplateId")).to_owned();
        item.selected_date_key = slot
            .and_then(|s| text(s, "startAtIso").get(..10))
            .unwrap_or(item.selected_date_key.trim())
            .to_owned();
        let timeframe = slot.map_or("", |s| text(s, "timeframe"));
        let suffix = first_non_blank([item.slot_source_id.as_str()]).unwrap_or("main");
        item.id = item.id.trim().to_owned();
        if let Some(d) = definition {
            item.kind = "sub_event".to_owned();
            item.sub_event_id = text(d, "id").to_owned();
            if item.id.is_empty() {
                item.id = format!("subevent:{}:{suffix}", item.sub_event_id);
            }
            item.label = first_non_blank([text(d, "name")])
                .unwrap_or("Optional sub event")
                .to_owned();
            item.detail = first_non_blank([text(d, "description"), timeframe])
                .unwrap_or_default()
                .to_owned();
        } else {
            item.kind = "event".to_owned();
            item.sub_event_id.clear();
            if item.id.is_empty() {
                item.id = format!("event:{}:{suffix}", item.source_id);
            }
            item.label = first_non_blank([text(self.parent, "title")])
                .unwrap_or("Event")
                .to_owned();
            item.detail = first_non_blank([timeframe, text(self.parent, "timeframe")])
                .unwrap_or_default()
                .to_owned();
        }
        item.resource_type.clear();
        item.amount = p.amount;
        item.currency = p.currency;
        item.quantity = 1;
        item.pricing_summary_rows = p.rows;
        item.status = first_non_blank([item.status.as_str(), self.state])
            .unwrap_or("draft")
            .to_owned();
        item.result_state = first_non_blank([item.result_state.as_str()])
            .unwrap_or("pending")
            .to_owned();
        item
    }

    fn main_quote(&self, slot: Option<Document>, item: CheckoutBasketItem) -> CheckoutQuote {
        let mut s = quote_slot(self.parent, slot.as_ref());
        s.vip_eligible = self.vip;
        let key;
        if !s.template.is_empty() {
            key = format!("base:{}", s.template);
            s.base_key = &key;
            s.base_label = "pricing.slot.base.price";
        }
        let mut p = calculate_slot_pricing(self.config, s, self.now);
        for promo in &self.promos {
            let before = p.amount;
            let (next, detail) = pricing_adjustment(before, promo.action.as_ref(), false);
            p.amount = next;
            let key = promo
                .id
                .as_deref()
                .or(promo.code.as_deref())
                .unwrap_or_default();
            p.rows.push(PricingSummaryRow {
                key: format!("promo:{key}"),
                label: "pricing.promo.code".to_owned(),
                detail: Some(detail),
                amount: Some(money(next - before)),
                currency: p.currency.clone(),
                multiplier: 1,
            });
        }
        p = p.finish_rounding(self.config, "rounding");
        CheckoutQuote {
            item: self.priced_item(slot.as_ref(), item, None, p),
            slot,
        }
    }

    fn optional_definition(&self, template: &str, id: &str) -> Option<&Document> {
        let templates = self
            .parent
            .get_array("slotTemplates")
            .into_iter()
            .flatten()
            .filter_map(Bson::as_document)
            .filter(|t| template.is_empty() || text(t, "id") == template);
        std::iter::once(self.parent)
            .chain(templates)
            .flat_map(|src| {
                src.get_array("subEventDefinitions")
                    .into_iter()
                    .flatten()
                    .filter_map(Bson::as_document)
            })
            .find(|d| text(d, "id") == id)
    }

    fn optional_quote(
        &self,
        quotes: &[CheckoutQuote],
        item: CheckoutBasketItem,
    ) -> Result<CheckoutBasketItem, StatusCode> {
        let id = item.sub_event_id.trim();
        let slot_id = item.slot_source_id.trim();
        if id.is_empty() || slot_id.is_empty() && quotes.len() != 1 {
            return Err(StatusCode::UNPROCESSABLE_ENTITY);
        }
        let q = quotes
            .iter()
            .find(|q| slot_id.is_empty() || slot_id == q.item.slot_source_id)
            .ok_or(StatusCode::UNPROCESSABLE_ENTITY)?;
        let d = self
            .optional_definition(&q.item.slot_template_id, id)
            .filter(|d| d.get_bool("optional") == Ok(true))
            .ok_or(StatusCode::UNPROCESSABLE_ENTITY)?;
        let cfg = read_pricing(d).map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        let mut s = quote_slot(self.parent, q.slot.as_ref());
        let key = format!("subevent:{id}:base");
        s.base_key = &key;
        s.base_label =
            first_non_blank([text(d, "name")]).unwrap_or("event.checkout.optional.sub.event");
        let mut p = calculate_slot_pricing(cfg.as_ref(), s, self.now)
            .finish_rounding(cfg.as_ref(), "rounding");
        if cfg.is_none() {
            p.currency = quotes[0].item.currency.clone();
        }
        Ok(self.priced_item(q.slot.as_ref(), item, Some(d), p))
    }

    fn resource_quote(&self, mut item: CheckoutBasketItem, currency: &str) -> CheckoutBasketItem {
        item.kind = "resource".to_owned();
        item.source_id = text(self.parent, "sourceId").to_owned();
        for s in [
            &mut item.id,
            &mut item.slot_source_id,
            &mut item.slot_template_id,
            &mut item.selected_date_key,
            &mut item.sub_event_id,
            &mut item.resource_type,
            &mut item.detail,
            &mut item.checkout_session_id,
            &mut item.created_at_iso,
            &mut item.updated_at_iso,
            &mut item.expires_at_iso,
        ] {
            *s = s.trim().to_owned();
        }
        item.label = first_non_blank([item.label.as_str()])
            .unwrap_or("Resource request")
            .to_owned();
        item.amount = 0.;
        item.currency = currency.to_owned();
        item.quantity = item.quantity.max(1);
        item.pricing_summary_rows.clear();
        item.status = first_non_blank([item.status.as_str(), self.state])
            .unwrap_or("draft")
            .to_owned();
        item.result_state = first_non_blank([item.result_state.as_str()])
            .unwrap_or("pending")
            .to_owned();
        item
    }
}

pub(super) fn checkout_line(item: &CheckoutBasketItem) -> CheckoutLineItem {
    CheckoutLineItem {
        id: item.id.clone(),
        kind: item.kind.clone(),
        label: item.label.clone(),
        detail: item.detail.clone(),
        amount: money(item.amount * f64::from(item.quantity.max(1))),
        currency: item.currency.clone(),
    }
}

/// Rebuild the order from the event, invitation and selected slot definitions.
pub async fn reprice_checkout(
    db: &Database,
    user: &Document,
    mut req: CheckoutRequest,
) -> Result<CheckoutRequest, StatusCode> {
    req.user_id = text(user, "userId").to_owned();
    req.source_id = req.source_id.trim().to_owned();
    if req.source_id.is_empty() || req.user_id.is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let parent = match checkout_parent(db, &req.source_id).await {
        Ok(row) => row,
        Err(StatusCode::NOT_FOUND)
            if !req
                .basket_items
                .iter()
                .flatten()
                .any(|i| matches!(i.kind.trim(), "event" | "sub_event")) =>
        {
            return Ok(req);
        }
        Err(status) => return Err(status),
    };
    if text(&parent, "workspaceGroupId") != text(user, "workspaceGroupId") {
        return Err(StatusCode::NOT_FOUND);
    }
    if !text(&parent, "cancelledAtIso").is_empty() {
        return Err(StatusCode::CONFLICT);
    }
    let source = text(&parent, "sourceId");
    let mut slot_id = req.slot_source_id.trim().to_owned();
    if slot_id.is_empty() && req.source_id != source {
        slot_id = req.source_id.clone();
    }
    req.source_id = source.to_owned();
    let cfg = read_pricing(&parent).map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let vip = vip_pricing_offer(db, source, &req.user_id)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let codes: Vec<_> = req
        .applied_promo_codes
        .iter()
        .flatten()
        .map(|code| code.to_uppercase())
        .collect();
    req.applied_promo_codes = distinct_ids(codes.iter().map(String::as_str))
        .into_iter()
        .map(Some)
        .collect();
    let configured = configured_promos(cfg.as_ref());
    let promos = req
        .applied_promo_codes
        .iter()
        .flatten()
        .map(|code| configured.get(code).ok_or(StatusCode::UNPROCESSABLE_ENTITY))
        .collect::<Result<Vec<_>, _>>()?;
    req.checkout_state = req.checkout_state.trim().to_owned();
    let ctx = QuoteContext {
        parent: &parent,
        state: &req.checkout_state,
        config: vip.as_ref().or(cfg.as_ref()),
        vip: vip.is_some(),
        promos,
        now: OffsetDateTime::now_utc(),
    };
    let incoming = std::mem::take(&mut req.basket_items);
    let mut main = Vec::new();
    let mut derived = Vec::new();
    for item in incoming.iter().flatten() {
        match item.kind.trim() {
            "event" => main.push(item.clone()),
            "sub_event" => {
                derived.push(item.slot_source_id.as_str());
                req.optional_sub_event_ids.push(item.sub_event_id.clone());
            }
            _ => (),
        }
    }
    req.optional_sub_event_ids =
        distinct_ids(req.optional_sub_event_ids.iter().map(String::as_str));
    let implicit = main.is_empty();
    if implicit {
        main.extend(
            distinct_ids(derived)
                .into_iter()
                .map(|slot_source_id| CheckoutBasketItem {
                    slot_source_id,
                    ..Default::default()
                }),
        );
        if main.is_empty() {
            main.push(CheckoutBasketItem::default());
        }
    }
    req.accepted_policy_ids = distinct_ids(req.accepted_policy_ids.iter().map(String::as_str));
    req.slot_source_id.clear();
    let mut quotes = Vec::with_capacity(main.len());
    for item in main {
        let slot = checkout_slot(
            db,
            &parent,
            first_non_blank([item.slot_source_id.as_str(), &slot_id]).unwrap_or_default(),
        )
        .await?;
        let q = ctx.main_quote(slot, item);
        if req.slot_source_id.is_empty() {
            req.slot_source_id = q.item.slot_source_id.clone();
        }
        if implicit {
            req.basket_items.push(Some(q.item.clone()));
        }
        quotes.push(q);
    }
    req.currency = quotes[0].item.currency.clone();
    let mut represented = BTreeSet::new();
    let mut index = 0;
    for item in incoming.into_iter().flatten() {
        let item = match item.kind.trim() {
            "event" => {
                index += 1;
                quotes[index - 1].item.clone()
            }
            "sub_event" => {
                let sub = ctx.optional_quote(&quotes, item)?;
                represented.insert(sub.sub_event_id.clone());
                sub
            }
            "resource" if !item.id.trim().is_empty() => ctx.resource_quote(item, &req.currency),
            _ => continue,
        };
        req.basket_items.push(Some(item));
    }
    for id in &req.optional_sub_event_ids {
        if represented.contains(id) {
            continue;
        }
        let sub = ctx.optional_quote(
            &quotes,
            CheckoutBasketItem {
                sub_event_id: id.clone(),
                ..Default::default()
            },
        )?;
        req.basket_items.push(Some(sub));
    }
    req.total_amount = 0.;
    req.line_items.clear();
    req.pricing_summary_rows.clear();
    for item in req.basket_items.iter().flatten() {
        if item.amount > 0.
            && !item.currency.is_empty()
            && !item.currency.eq_ignore_ascii_case(&req.currency)
        {
            return Err(StatusCode::UNPROCESSABLE_ENTITY);
        }
        let line = checkout_line(item);
        req.total_amount += line.amount;
        req.line_items.push(line);
        req.pricing_summary_rows
            .extend_from_slice(&item.pricing_summary_rows);
    }
    req.total_amount = money(req.total_amount);
    Ok(req)
}

pub async fn invitation_pricing(
    db: &Database,
    id: &str,
    uid: &str,
) -> Result<Option<PricingConfig>, StatusCode> {
    let parent = match checkout_parent(db, id).await {
        Err(StatusCode::NOT_FOUND) => return Ok(None),
        other => other?,
    };
    vip_pricing_offer(db, text(&parent, "sourceId"), uid)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}
