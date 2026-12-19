use super::{
    activities_members::text,
    event_ownership::stored_status,
    event_slot_read_model::{generated_slot, refresh_event_slots},
};
use crate::{
    common::dto::shared_dtos::PricingConfig,
    domain::{
        events::dto::events_dtos::{
            CheckoutBasket, CheckoutOptionalSubEvent, CheckoutReservations, CheckoutSlot,
            CheckoutSlotDay, CheckoutSlotsQuery, CheckoutSlotsResult, PricingSummaryRow,
        },
        payments::api::service_slot_pricing::{
            SlotPricing, money, preview_slot_pricing, read_pricing,
        },
    },
};
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
    error::Result,
};
use myscoutee_base::{
    common::{first_non_blank, parse_exact_instant, sortable_date},
    domain::accounts::{count, profile_strings},
};
use std::collections::{HashMap, HashSet};
use time::OffsetDateTime;

fn definition_score(row: &Document, uid: &str) -> i32 {
    let length = |key: &str| row.get_array(key).map_or(0, |a| a.len() as i32);
    let mut score = length("slotTemplates") * 100
        + length("subEventDefinitions") * 40
        + length("subEvents") * 10;
    if generated_slot(row) {
        score -= 10000;
    }
    if text(row, "ownerUserId") == uid {
        score += 2000;
    }
    if text(row, "creatorUserId") == uid {
        score += 1000;
    }
    if profile_strings(row, "admins").iter().any(|id| id == uid) {
        score += 400;
    }
    score += if row.get_bool("subEventsEnabled") == Ok(false) {
        -500
    } else {
        100
    };
    if row.get_bool("slotsEnabled") == Ok(true) {
        score += 500;
    }
    if stored_status(row) == "A" {
        score += 5;
    }
    score
}

async fn preferred_definition(
    db: &Database,
    id: &str,
    uid: &str,
    checkout: bool,
) -> Result<Option<Document>> {
    let mut projection = doc! {
    "sourceId":1,"workspaceGroupId":1,"ownerUserId":1,"creatorUserId":1,"admins":1,"status":1,"generated":1,"eventType":1,"parentEventId":1,
    "subEventsEnabled":1,"slotsEnabled":1,"slotTemplates":1,"subEventDefinitions":1,"subEvents.id":1,"upcomingSlots":1,
    "mode":1,"title":1,"timeframe":1,"startAtIso":1,"endAtIso":1,"pricing":1};
    if !checkout {
        projection.remove("subEvents.id");
        projection.remove("upcomingSlots");
        for key in [
            "subEvents",
            "capacityMin",
            "capacityMax",
            "subtitle",
            "location",
            "frequency",
            "mingleConfiguration",
            "slotTemplateId",
            "acceptedMembers",
            "pendingMembers",
        ] {
            projection.insert(key, 1);
        }
    }
    let mut rows = db
        .collection::<Document>("events")
        .find(doc! {"sourceId":id})
        .projection(projection)
        .await?;
    let mut best = None;
    let mut best_score = i32::MIN;
    while let Some(row) = rows.try_next().await? {
        let score = definition_score(&row, uid);
        if score > best_score {
            best = Some(row);
            best_score = score;
        }
    }
    Ok(best)
}

pub async fn checkout_parent(
    db: &Database,
    user: &Document,
    id: &str,
) -> Result<Option<(Document, String)>> {
    definition_parent(db, user, id, true).await
}
pub(super) async fn definition_parent(
    db: &Database,
    user: &Document,
    id: &str,
    checkout: bool,
) -> Result<Option<(Document, String)>> {
    let id = id.trim();
    let uid = text(user, "userId");
    let workspace = text(user, "workspaceGroupId");
    if id.is_empty() || uid.is_empty() {
        return Ok(None);
    }
    let Some(selected) = preferred_definition(db, id, uid, checkout)
        .await?
        .filter(|row| text(row, "workspaceGroupId") == workspace)
    else {
        return Ok(None);
    };
    let id = if generated_slot(&selected) {
        first_non_blank([text(&selected, "parentEventId"), id]).unwrap_or(id)
    } else {
        id
    }
    .to_owned();
    if checkout {
        refresh_event_slots(db, &id).await?
    } else if id == text(&selected, "sourceId") {
        return Ok(Some((selected, id)));
    }
    let parent = preferred_definition(db, &id, uid, checkout)
        .await?
        .unwrap_or(selected);
    Ok((text(&parent, "workspaceGroupId") == workspace).then_some((parent, id)))
}

fn checkout_date(s: &str) -> Option<i64> {
    let date = s.trim().get(..10)?;
    parse_exact_instant(&format!("{date}T00:00:00Z")).map(|d| d.unix_timestamp() * 1000)
}
fn occurrences<'a>(
    parent: &'a Document,
    q: &CheckoutSlotsQuery,
    past: bool,
    basket: bool,
    now: OffsetDateTime,
) -> Vec<&'a Document> {
    let from = first_non_blank([q.range_start.as_str(), &q.anchor_date]).and_then(checkout_date);
    let mut to = checkout_date(&q.range_end);
    if !past && q.view.trim().eq_ignore_ascii_case("day") && from == to {
        to = None;
    }
    let now = (now.unix_timestamp_nanos() / 1000000) as i64;
    parent
        .get_array("upcomingSlots")
        .into_iter()
        .flatten()
        .filter_map(Bson::as_document)
        .filter(|slot| {
            let start = sortable_date(text(slot, "startAtIso"));
            let end = sortable_date(text(slot, "endAtIso"));
            let end = if end <= 0 { start } else { end };
            end > 0
                && (end <= now) == past
                && (basket
                    || from.is_none_or(|d| end >= d) && to.is_none_or(|d| start < d + 86400000))
        })
        .collect()
}
async fn booked_slots(db: &Database, uid: &str, slots: &[&Document]) -> Result<HashSet<String>> {
    let ids: Vec<&str> = slots
        .iter()
        .map(|s| text(s, "id"))
        .filter(|id| !id.is_empty())
        .collect();
    let mut booked = HashSet::new();
    if !ids.is_empty() {
        let mut members = db
            .collection::<Document>("activityMembers")
            .find(doc! {"ownerType":"event","ownerId":{"$in":ids},"userId":uid,"status":"accepted"})
            .projection(doc! {"_id":0,"ownerId":1})
            .await?;
        while let Some(row) = members.try_next().await? {
            booked.insert(text(&row, "ownerId").to_owned());
        }
    }
    Ok(booked)
}
fn number(row: &Document, key: &str) -> i32 {
    count(row, key).max(0) as i32
}
fn checkout_slot(
    row: &Document,
    cfg: Option<&PricingConfig>,
    reserved: i32,
    booked: bool,
    now: OffsetDateTime,
) -> CheckoutSlot {
    let id = text(row, "id");
    let template = text(row, "slotTemplateId");
    let start = text(row, "startAtIso");
    let total = number(row, "capacityTotal");
    let accepted = number(row, "acceptedMembers");
    let pending = number(row, "pendingMembers");
    let quote = preview_slot_pricing(
        cfg,
        SlotPricing {
            template,
            starts_at: start,
            capacity: total,
            accepted,
            ..Default::default()
        },
        now,
    );
    CheckoutSlot {
        id: id.to_owned(),
        slot_source_id: id.to_owned(),
        parent_event_id: text(row, "parentEventId").to_owned(),
        slot_template_id: template.to_owned(),
        title: row.get_str("title").ok().map(str::to_owned),
        timeframe: text(row, "timeframe").to_owned(),
        start_at_iso: start.to_owned(),
        end_at_iso: text(row, "endAtIso").to_owned(),
        capacity_total: total,
        accepted_members: accepted,
        pending_members: pending,
        available_slots: (total - accepted - pending - reserved).max(0),
        booked_by_viewer: booked,
        amount: quote.amount,
        currency: quote.currency,
        pricing_summary_rows: quote.rows,
    }
}
fn days(slots: &[CheckoutSlot]) -> Vec<CheckoutSlotDay> {
    let mut days = Vec::new();
    let mut positions = HashMap::new();
    for slot in slots {
        let ms = sortable_date(&slot.start_at_iso);
        if ms <= 0 {
            continue;
        }
        let Ok(start) = OffsetDateTime::from_unix_timestamp(ms / 1000) else {
            continue;
        };
        let key = start.date().to_string();
        let index = *positions.entry(key.clone()).or_insert_with(|| {
            days.push(CheckoutSlotDay {
                date_key: key,
                slot_count: 0,
                available_slots: 0,
                booked_by_viewer: false,
                lowest_amount: 0.,
                currency: None,
            });
            days.len() - 1
        });
        let day = &mut days[index];
        day.slot_count += 1;
        day.booked_by_viewer |= slot.booked_by_viewer;
        if slot.available_slots > 0 && (day.available_slots == 0 || slot.amount < day.lowest_amount)
        {
            day.lowest_amount = slot.amount.max(0.);
        }
        day.available_slots += slot.available_slots;
        day.currency = Some(slot.currency.clone());
    }
    days
}

fn basket_slots(
    parent: &Document,
    basket: Option<&CheckoutBasket>,
    slots: Vec<CheckoutSlot>,
    currency: &str,
) -> Vec<CheckoutSlot> {
    let Some(basket) = basket else {
        return Vec::new();
    };
    let current: HashMap<_, _> = slots
        .into_iter()
        .map(|slot| (slot.id.clone(), slot))
        .collect();
    basket
        .items
        .iter()
        .filter(|item| item.kind == "event" && !item.slot_source_id.is_empty())
        .map(|item| {
            let id = &item.slot_source_id;
            let paid = item.result_state == "succeeded";
            if !paid && let Some(slot) = current.get(id) {
                return slot.clone();
            }
            let (start, end) = if item.selected_date_key.is_empty() {
                (
                    text(parent, "startAtIso").to_owned(),
                    text(parent, "endAtIso").to_owned(),
                )
            } else {
                (
                    format!("{}T00:00:00.000Z", item.selected_date_key),
                    format!("{}T23:59:59.000Z", item.selected_date_key),
                )
            };
            let qty = item.quantity.max(1);
            CheckoutSlot {
                id: id.clone(),
                slot_source_id: id.clone(),
                parent_event_id: text(parent, "sourceId").to_owned(),
                slot_template_id: item.slot_template_id.clone(),
                title: parent.get_str("title").ok().map(str::to_owned),
                timeframe: first_non_blank([item.detail.as_str(), text(parent, "timeframe")])
                    .unwrap_or("Selected slot")
                    .to_owned(),
                start_at_iso: start,
                end_at_iso: end,
                capacity_total: qty,
                accepted_members: 0,
                pending_members: 0,
                available_slots: qty,
                booked_by_viewer: paid,
                amount: item.amount.max(0.),
                currency: first_non_blank([item.currency.as_str()])
                    .unwrap_or(currency)
                    .to_owned(),
                pricing_summary_rows: item.pricing_summary_rows.clone(),
            }
        })
        .collect()
}

fn checkout_currency(cfg: Option<&PricingConfig>, fallback: &str) -> String {
    cfg.and_then(|c| c.currency.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_uppercase)
        .unwrap_or_else(|| fallback.to_owned())
}
fn optional_events(
    parent: &Document,
    reservations: &HashMap<String, i32>,
    fallback: &str,
) -> Result<Vec<CheckoutOptionalSubEvent>> {
    let mut items = Vec::new();
    if parent.get_bool("subEventsEnabled") != Ok(true) {
        return Ok(items);
    }
    let templates = parent
        .get_array("slotTemplates")
        .into_iter()
        .flatten()
        .filter_map(Bson::as_document);
    let mut seen = HashSet::new();
    for src in std::iter::once(parent).chain(templates) {
        for (i, v) in src
            .get_array("subEventDefinitions")
            .into_iter()
            .flatten()
            .enumerate()
        {
            let Some(d) = v.as_document() else { continue };
            let id = text(d, "id");
            let key = if id.is_empty() {
                format!("subevent-{}", i + 1)
            } else {
                id.to_owned()
            };
            if !seen.insert(key) || d.get_bool("optional") != Ok(true) {
                continue;
            }
            let cfg = read_pricing(d)?;
            let capacity = number(d, "capacityMax");
            let reserved = reservations.get(id).copied().unwrap_or_default();
            let name = text(d, "name");
            let mut item = CheckoutOptionalSubEvent {
                id: first_non_blank([id]).unwrap_or("optional").to_owned(),
                name: first_non_blank([name, id])
                    .unwrap_or("Optional sub event")
                    .to_owned(),
                description: d.get_str("description").ok().map(str::to_owned),
                start_at: None,
                end_at: None,
                capacity_total: capacity,
                reserved_count: reserved,
                available_count: (capacity - reserved).max(0),
                amount: 0.,
                currency: checkout_currency(cfg.as_ref(), fallback),
                pricing_summary_rows: Vec::new(),
            };
            if let Some(cfg) = cfg.filter(|c| c.enabled != Some(false)) {
                item.amount = money(cfg.base_price.unwrap_or_default().max(0.));
                item.pricing_summary_rows.push(PricingSummaryRow {
                    key: format!("subevent:{}:base", item.id),
                    label: first_non_blank([name])
                        .unwrap_or("Optional sub event")
                        .to_owned(),
                    detail: None,
                    amount: Some(item.amount),
                    currency: item.currency.clone(),
                    multiplier: 1,
                });
            }
            items.push(item);
        }
    }
    Ok(items)
}

pub async fn checkout_slots(
    db: &Database,
    parent: &Document,
    event_id: String,
    uid: &str,
    q: CheckoutSlotsQuery,
    basket: Option<CheckoutBasket>,
    reservations: CheckoutReservations,
) -> Result<CheckoutSlotsResult> {
    let past = q.order.trim().eq_ignore_ascii_case("past");
    let basket_view = q.view.trim().eq_ignore_ascii_case("basket");
    let now = OffsetDateTime::now_utc();
    let occurrences = occurrences(parent, &q, past, basket_view, now);
    let booked = booked_slots(db, uid, &occurrences).await?;
    let cfg = read_pricing(parent)?;
    let mut currency = checkout_currency(cfg.as_ref(), "USD");
    let mut slots: Vec<_> = occurrences
        .into_iter()
        .map(|row| {
            let id = text(row, "id");
            checkout_slot(
                row,
                cfg.as_ref(),
                reservations.slots.get(id).copied().unwrap_or_default(),
                booked.contains(id),
                now,
            )
        })
        .collect();
    let order = |s: &CheckoutSlot| {
        let ms = sortable_date(&s.start_at_iso);
        if past { ms.saturating_neg() } else { ms }
    };
    slots.sort_by_key(order);
    let days = days(&slots);
    if basket_view {
        slots = basket_slots(parent, basket.as_ref(), slots, &currency);
        slots.sort_by_key(order);
    }
    if let Some(first) = slots.first() {
        currency = first.currency.clone();
    }
    let optional_sub_events = optional_events(parent, &reservations.optional, &currency)?;
    let offset = q.cursor.trim().parse::<i32>().unwrap_or_default().max(0) as usize;
    let limit = q.limit.unwrap_or(15).clamp(1, 60) as usize;
    let from = offset.min(slots.len());
    let to = (from + limit).min(slots.len());
    let result = CheckoutSlotsResult {
        event_id,
        mode: parent.get_str("mode").ok().map(str::to_owned),
        days,
        total: slots.len() as i32,
        next_cursor: (to < slots.len()).then(|| to.to_string()),
        slots: slots.drain(from..to).collect(),
        currency,
        optional_sub_events,
        checkout_basket: basket,
    };
    Ok(result)
}
