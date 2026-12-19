use super::{
    asset_requests::{
        asset_requests, deduplicate_requests, deleted_request, request_id, request_kind,
    },
    asset_tickets::{optional, summarize, text},
};
use crate::{
    common::dto::shared_dtos as shared,
    domain::{
        access::security::member_policy_facts::event_member_allowed,
        assets::dto::assets_dtos::{Asset, AssetBorrowWindow, AssetDetail, AssetRequestMetrics},
        events::service::event_ownership::{find_by_id_or_source_id, normalized_status},
        payments::api::currency::currency_digits,
    },
};
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{self, Bson, Document, doc},
    error::Result,
};
use myscoutee_base::{
    common::{distinct_ids, util::sortable_date},
    domain::accounts::{
        FriendshipReads, count, profile_strings, service::friendship_facts::FriendshipFacts,
    },
};
use std::collections::{HashMap, HashSet};
use time::OffsetDateTime;

fn request_end(req: &Document) -> i64 {
    let b = req.get_document("booking").ok();
    let start = sortable_date(
        b.and_then(|v| optional(text(v, "startAtIso")))
            .unwrap_or_else(|| text(req, "requestedAtIso")),
    );
    if start == 0 {
        return 0;
    }
    let end = b.map_or(0, |v| sortable_date(text(v, "endAtIso")));
    if end <= start { start + 86400000 } else { end }
}

fn request_metrics(asset: &Document, now: i64) -> AssetRequestMetrics {
    let mut m = AssetRequestMetrics::default();
    for req in asset_requests(asset).filter(|r| request_end(r) >= now) {
        if text(req, "requestKind") == "manual" {
            m.assigned_items += 1
        } else if text(req, "status") == "accepted" {
            m.borrowed_items += 1
        } else if !deleted_request(req) {
            m.pending_items += 1
        }
    }
    m.active_items = m.assigned_items + m.borrowed_items;
    m.all_items = m.active_items + m.pending_items;
    m
}

pub(super) fn asset_user_active(user: &Document) -> bool {
    !matches!(
        text(user, "profileStatus"),
        "blocked" | "deleted" | "inactive"
    ) && !matches!(
        text(user, "status").to_ascii_uppercase().as_str(),
        "B" | "D" | "I"
    )
}

#[derive(Default)]
pub(super) struct AssetAudience {
    users: HashMap<String, Document>,
    managers: HashMap<String, HashSet<String>>,
    participants: HashMap<String, HashSet<String>>,
    active_manager: HashSet<String>,
}

impl AssetAudience {
    pub(super) async fn load(db: &Database, assets: &[Document], viewer: &str) -> Result<Self> {
        let mut a = Self::default();
        let mut by_id = HashMap::new();
        let mut users = HashSet::from([viewer.to_owned()]);
        for asset in assets {
            let id = text(asset, "assetId");
            if id.is_empty() {
                continue;
            }
            by_id.insert(id, asset);
            users.insert(text(asset, "ownerUserId").to_owned());
            for req in asset_requests(asset).filter(|r| text(r, "status") == "accepted") {
                let uid = text(req, "userId");
                a.participants
                    .entry(id.to_owned())
                    .or_default()
                    .insert(uid.to_owned());
                users.insert(uid.to_owned());
            }
        }
        if by_id.is_empty() {
            return Ok(a);
        }
        let mut rows=db.collection::<Document>("activityMembers").find(doc!{"ownerType":"asset","ownerId":{"$in":by_id.keys().copied().collect::<Vec<_>>()}}).projection(doc!{"ownerId":1,"userId":1,"status":1,"role":1}).await?;
        while let Some(row) = rows.try_next().await? {
            let id = text(&row, "ownerId");
            let uid = text(&row, "userId");
            if uid.is_empty() {
                continue;
            }
            if !matches!(text(&row, "status"), "deleted" | "pending") {
                a.participants
                    .entry(id.to_owned())
                    .or_default()
                    .insert(uid.to_owned());
            }
            if text(&row, "status") == "accepted"
                && matches!(text(&row, "role"), "Manager" | "Admin")
            {
                let Some(asset) = by_id.get(id) else { continue };
                if uid == text(asset, "ownerUserId")
                    && !text(asset, "ownerReleasedAtIso").is_empty()
                {
                    continue;
                }
                a.managers
                    .entry(id.to_owned())
                    .or_default()
                    .insert(uid.to_owned());
                users.insert(uid.to_owned());
            }
        }
        users.remove("");
        a.users = summarize(
            db,
            "users",
            "userId",
            users.iter().map(String::as_str).collect(),
            doc! {"userId":1,"name":1,"images":1,"status":1,"profileStatus":1},
        )
        .await?;
        for (id, members) in &a.managers {
            if members
                .iter()
                .any(|uid| uid != text(by_id[id.as_str()], "ownerUserId") && a.active(uid))
            {
                a.active_manager.insert(id.to_owned());
            }
        }
        Ok(a)
    }
    pub(super) fn active(&self, uid: &str) -> bool {
        self.users.get(uid).is_some_and(asset_user_active)
    }
    pub(super) fn manager(&self, id: &str, uid: &str) -> bool {
        self.managers.get(id).is_some_and(|ids| ids.contains(uid))
    }
    fn menu(&self, asset: &Document, viewer: &str) -> Vec<String> {
        let mut result = vec![];
        if viewer.is_empty() {
            return result;
        }
        let id = text(asset, "assetId");
        let status = text(asset, "status");
        let same = text(asset, "ownerUserId") == viewer;
        let released = !text(asset, "ownerReleasedAtIso").is_empty();
        if status == "T" {
            if same && !released {
                result.push("restore".into())
            }
            return result;
        }
        if status == "UR"
            && released
            && !same
            && self.active(viewer)
            && (self.manager(id, viewer)
                || !self.active_manager.contains(id)
                    && self
                        .participants
                        .get(id)
                        .is_some_and(|ids| ids.contains(viewer)))
        {
            result.push("takeOver".into())
        }
        result.push("share".into());
        if same && !released && !suppressed_asset(asset) {
            result.extend(["edit".to_owned(), "delete".to_owned()])
        }
        result
    }

    pub(super) fn can_manage(&self, asset: &Document, viewer: &str) -> bool {
        self.active(viewer)
            && text(asset, "status") != "T"
            && if viewer == text(asset, "ownerUserId") {
                text(asset, "ownerReleasedAtIso").is_empty()
            } else {
                self.manager(text(asset, "assetId"), viewer)
            }
    }

    fn requests(&self, asset: &Document, viewer: &str) -> Vec<shared::AssetMemberRequest> {
        let id = text(asset, "assetId");
        let owner = text(asset, "ownerUserId");
        let manager = self.can_manage(asset, viewer);
        deduplicate_requests(asset_requests(asset).cloned().collect())
            .iter()
            .filter(|r| !deleted_request(r))
            .map(|r| {
                let uid = text(r, "userId");
                let status = if text(r, "status") == "accepted" {
                    "accepted"
                } else {
                    "pending"
                };
                let gender = if text(r, "gender") == "woman" {
                    "woman"
                } else {
                    "man"
                };
                let mut actions = vec![];
                if manager
                    && !uid.is_empty()
                    && uid != owner
                    && status == "accepted"
                    && self.active(uid)
                    && !self.manager(id, uid)
                {
                    actions.push("makeManager".into())
                }
                shared::AssetMemberRequest {
                    id: optional(&request_id(r)).map(str::to_owned),
                    user_id: optional(uid).map(str::to_owned),
                    name: text(r, "name").to_owned(),
                    initials: text(r, "initials").to_owned(),
                    gender: gender.into(),
                    status: status.into(),
                    note: text(r, "note").to_owned(),
                    request_kind: request_kind(text(r, "requestKind")).to_owned(),
                    requested_at_iso: optional(text(r, "requestedAtIso")).map(str::to_owned),
                    booking: r
                        .get_document("booking")
                        .ok()
                        .map(|b| request_booking_fields(b, !viewer.is_empty() && viewer == uid)),
                    menu_actions: actions,
                }
            })
            .collect()
    }

    pub(super) fn detail(&self, asset: &Document, viewer: &str, now: i64) -> Result<AssetDetail> {
        let kind = text(asset, "type");
        let owner = text(asset, "ownerUserId");
        let user = self.users.get(owner);
        let field = |k| text(asset, k).to_owned();
        let capacity_total = count(asset, "capacityTotal").max(1);
        let quantity = match asset.get("quantity") {
            None | Some(Bson::Null) if kind == "Supplies" => capacity_total,
            None | Some(Bson::Null) => 1,
            _ => count(asset, "quantity"),
        };
        let policies = asset
            .get_array("policies")
            .into_iter()
            .flatten()
            .filter_map(Bson::as_document)
            .map(|p| {
                let id = optional(text(p, "id"))
                    .map(str::to_owned)
                    .unwrap_or_else(|| request_id(p));
                shared::PolicyItem {
                    id: optional(&id).map(str::to_owned),
                    title: Some(text(p, "title").to_owned()),
                    description: Some(text(p, "description").to_owned()),
                    required: Some(p.get_bool("required").unwrap_or(true)),
                }
            })
            .collect();
        Ok(AssetDetail {
            id: field("assetId"),
            r#type: super::asset_document::valid_asset_type(kind).then(|| kind.to_owned()),
            title: field("title"),
            subtitle: field("subtitle"),
            category: field("category"),
            city: field("city"),
            capacity_total,
            quantity,
            details: field("details"),
            image_url: field("imageUrl"),
            source_link: field("sourceLink"),
            routes: normalized_strings(asset, "routes"),
            policies_enabled: asset.get_bool("policiesEnabled") == Ok(true),
            policies,
            pricing: asset
                .get_document("pricing")
                .ok()
                .cloned()
                .map(bson::from_document)
                .transpose()?,
            visibility: match text(asset, "visibility") {
                v @ ("Friends only" | "Invitation only") => v.to_owned(),
                _ => "Public".into(),
            },
            status: field("status"),
            owner_user_id: optional(owner).map(str::to_owned),
            owner_name: user.map(|p| text(p, "name").to_owned()),
            requests: self.requests(asset, viewer),
            metrics: request_metrics(asset, now),
            menu_actions: self.menu(asset, viewer),
            owner_released_at_iso: field("ownerReleasedAtIso"),
            borrow_window: None,
            owner_avatar_url: user.and_then(|p| profile_strings(p, "images").into_iter().next()),
            moderation_status: asset.get_str("moderationStatus").ok().map(str::to_owned),
        })
    }
}

fn normalized_strings(d: &Document, key: &str) -> Vec<String> {
    distinct_ids(profile_strings(d, key).iter().map(String::as_str))
}

fn booking_amount(b: &Document, key: &str) -> Option<f64> {
    asset_number(b, key).map(|amount| amount.max(0.0))
}
pub(super) fn asset_number(b: &Document, key: &str) -> Option<f64> {
    let amount = match b.get(key)? {
        Bson::Double(n) => *n,
        Bson::Int32(n) => f64::from(*n),
        Bson::Int64(n) => *n as f64,
        _ => return None,
    };
    amount.is_finite().then_some(amount)
}

pub(super) fn request_booking(b: &Document) -> shared::AssetRequestBooking {
    request_booking_fields(b, true)
}

fn request_booking_fields(b: &Document, include_private: bool) -> shared::AssetRequestBooking {
    let field = |k| optional(text(b, k)).map(str::to_owned);
    shared::AssetRequestBooking {
        event_id: field("eventId"),
        event_title: field("eventTitle"),
        sub_event_id: field("subEventId"),
        sub_event_title: field("subEventTitle"),
        slot_key: field("slotKey"),
        slot_label: field("slotLabel"),
        timeframe: field("timeframe"),
        start_at_iso: field("startAtIso"),
        end_at_iso: field("endAtIso"),
        quantity: (!matches!(b.get("quantity"), None | Some(Bson::Null)))
            .then(|| count(b, "quantity")),
        total_amount: booking_amount(b, "totalAmount"),
        previous_total_amount: booking_amount(b, "previousTotalAmount"),
        currency: field("currency"),
        accepted_policy_ids: if include_private {
            normalized_strings(b, "acceptedPolicyIds")
        } else {
            Vec::new()
        },
        payment_session_id: if include_private {
            field("paymentSessionId")
        } else {
            None
        },
        inventory_applied: (b.get_bool("inventoryApplied") == Ok(true)).then_some(true),
    }
}

pub async fn referenced_asset_details(
    db: &Database,
    viewer: &str,
    ids: Vec<String>,
) -> Result<Vec<AssetDetail>> {
    if viewer.is_empty() || ids.is_empty() {
        return Ok(vec![]);
    }
    query_asset_details(
        db,
        viewer,
        doc! {"assetId":{"$in":distinct_ids(ids.iter().map(String::as_str))}},
        true,
    )
    .await
}

pub async fn assignable_asset_details(
    db: &Database,
    subject: &Document,
    owner: &str,
    sub: &str,
    ids: Vec<String>,
) -> Result<Vec<AssetDetail>> {
    let profile = text(subject, "userId");
    let account = asset_account(subject);
    let ids = distinct_ids(ids.iter().map(String::as_str));
    if account.is_empty() || owner.is_empty() || sub.is_empty() || ids.is_empty() {
        return Ok(vec![]);
    }
    // Bookings are held by the selected profile. Ownership and membership belong to its account.
    let mut eligible = HashSet::new();
    let mut borrowed=db.collection::<Document>("assetRequests").find(doc!{
 "userId":profile,"assetId":{"$in":&ids},"requestKind":"borrow","status":{"$in":["pending","accepted"]},
 "booking.eventId":owner,"booking.subEventId":sub
 }).projection(doc!{"assetId":1}).await?;
    while let Some(row) = borrowed.try_next().await? {
        eligible.insert(text(&row, "assetId").to_owned());
    }
    let mut members = db
        .collection::<Document>("activityMembers")
        .find(
            doc! {"ownerType":"asset","ownerId":{"$in":&ids},"userId":account,"status":"accepted"},
        )
        .projection(doc! {"ownerId":1})
        .await?;
    while let Some(row) = members.try_next().await? {
        eligible.insert(text(&row, "ownerId").to_owned());
    }
    let query = doc! {"assetId":{"$in":ids},"$or":[{"ownerUserId":account},{"assetId":{"$in":eligible.into_iter().collect::<Vec<_>>()}}]};
    query_asset_details(db, account, query, false).await
}

async fn query_asset_details(
    db: &Database,
    viewer: &str,
    query: Document,
    include_under_review: bool,
) -> Result<Vec<AssetDetail>> {
    let mut rows = db.collection::<Document>("assets").find(query).await?;
    let mut assets = vec![];
    while let Some(row) = rows.try_next().await? {
        let status = normalized_status(&text(&row, "status").to_ascii_lowercase());
        if (include_under_review || status != "UR")
            && !matches!(status.as_str(), "B" | "D" | "I" | "T")
        {
            assets.push(row)
        }
    }
    let audience = AssetAudience::load(db, &assets, viewer).await?;
    let now = (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1000000) as i64;
    assets
        .iter()
        .map(|asset| audience.detail(asset, viewer, now))
        .collect()
}
fn asset_moderated(row: &Document) -> bool {
    text(row, "status") == "B"
        && matches!(
            text(row, "moderationStatus"),
            "under-review" | "rejected" | "blocked"
        )
}
pub(super) fn suppressed_asset(row: &Document) -> bool {
    matches!(
        normalized_status(&text(row, "status").to_ascii_lowercase()).as_str(),
        "UR" | "B" | "D" | "I" | "T"
    )
}
pub(super) async fn borrow_window(
    db: &Database,
    event: &str,
    sub: &str,
) -> Result<Option<AssetBorrowWindow>> {
    if event.is_empty() || sub.is_empty() {
        return Ok(None);
    }
    let root = event
        .split_once(&format!(":{sub}:"))
        .map(|v| v.0)
        .filter(|v| !v.is_empty())
        .unwrap_or(event);
    let Some(row) = find_by_id_or_source_id(db, root).await? else {
        return Ok(None);
    };
    if text(&row, "status") != "A" {
        return Ok(None);
    }
    for item in row
        .get_array("subEvents")
        .into_iter()
        .flatten()
        .filter_map(Bson::as_document)
    {
        let start = text(item, "startAt");
        let end = text(item, "endAt");
        if text(item, "id") == sub && !start.is_empty() && !end.is_empty() {
            return Ok(Some(AssetBorrowWindow {
                event_id: Some(optional(text(&row, "sourceId")).unwrap_or(event).to_owned()),
                sub_event_id: Some(sub.into()),
                start_at_iso: Some(start.into()),
                end_at_iso: Some(end.into()),
            }));
        }
    }
    Ok(None)
}

fn visible_asset(row: &Document, friends: &HashSet<String>) -> bool {
    if !matches!(text(row, "status"), "A" | "active") {
        return false;
    }
    match text(row, "visibility") {
        "Invitation only" => false,
        "Friends only" => friends.contains(text(row, "ownerUserId")),
        _ => true,
    }
}

pub async fn asset_detail(
    db: &Database,
    user: &Document,
    id: &str,
    event: &str,
    sub: &str,
) -> Result<Option<AssetDetail>> {
    let viewer = asset_account(user);
    if viewer.is_empty() || id.is_empty() {
        return Ok(None);
    }
    let mut window = None;
    if !event.is_empty() || !sub.is_empty() {
        if event.is_empty()
            || sub.is_empty()
            || !event_member_allowed(db, "asset.borrow.request", event, user).await?
        {
            return Ok(None);
        }
        window = borrow_window(db, event, sub).await?;
        if window.is_none() {
            return Ok(None);
        }
    }
    let Some(row) = db
        .collection::<Document>("assets")
        .find_one(doc! {"assetId":id})
        .await?
    else {
        return Ok(None);
    };
    let same = viewer == text(&row, "ownerUserId");
    if suppressed_asset(&row) && !(window.is_none() && same && asset_moderated(&row)) {
        return Ok(None);
    }
    if !same {
        let friends = if text(&row, "visibility") == "Friends only" {
            FriendshipFacts(db)
                .load_friend_ids(viewer)
                .await
                .map_err(|e| mongodb::error::Error::custom(e.to_string()))?
        } else {
            HashSet::new()
        };
        if !visible_asset(&row, &friends) {
            return Ok(None);
        }
    }
    let audience = AssetAudience::load(db, std::slice::from_ref(&row), viewer).await?;
    let mut result = audience.detail(
        &row,
        viewer,
        (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1000000) as i64,
    )?;
    result.borrow_window = window;
    Ok(Some(result))
}
pub(crate) fn asset_account(user: &Document) -> &str {
    optional(text(user, "accountUserId")).unwrap_or_else(|| text(user, "userId"))
}

fn asset_price_label(pricing: Option<&shared::PricingConfig>) -> Option<String> {
    let p = pricing.filter(|p| p.enabled == Some(true))?;
    let Some(amount) = p.base_price.filter(|a| a.is_finite() && *a > 0.0) else {
        return Some("Free borrow".into());
    };
    let currency = p
        .currency
        .as_deref()
        .map(str::trim)
        .and_then(optional)
        .unwrap_or("USD");
    if currency_digits(currency).is_none() {
        return Some(format!("{currency} {:.0}", amount.round()));
    }
    // Java 25 NumberFormat with Locale.US and zero fractional digits.
    let symbol = match currency {
        "AUD" => "A$",
        "BRL" => "R$",
        "CAD" => "CA$",
        "CNY" => "CN¥",
        "EUR" => "€",
        "GBP" => "£",
        "HKD" => "HK$",
        "ILS" => "₪",
        "INR" => "₹",
        "JPY" => "¥",
        "KRW" => "₩",
        "MXN" => "MX$",
        "NZD" => "NZ$",
        "PHP" => "₱",
        "TWD" => "NT$",
        "USD" => "$",
        "VND" => "₫",
        "XAF" => "FCFA",
        "XCD" => "EC$",
        "XCG" => "Cg.",
        "XOF" => "F CFA",
        "XPF" => "CFPF",
        "XXX" => "¤",
        _ => currency,
    };
    let digits = format!("{:.0}", amount.round_ties_even());
    let mut label = symbol.to_owned();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            label.push(',')
        }
        label.push(ch)
    }
    Some(label)
}

pub(super) fn asset_card(d: AssetDetail) -> Asset {
    let location_label = if d.r#type.as_deref() == Some("Accommodation") {
        d.routes.first().unwrap_or(&d.city)
    } else {
        &d.city
    }
    .to_owned();
    let policy_count = if d.policies_enabled {
        d.policies.len() as i64
    } else {
        0
    };
    Asset {
        id: d.id,
        r#type: d.r#type,
        title: d.title,
        subtitle: d.subtitle,
        category: d.category,
        city: d.city,
        capacity_total: d.capacity_total,
        quantity: d.quantity,
        description: d.details,
        image_url: d.image_url,
        source_link: d.source_link,
        location_label,
        price_label: asset_price_label(d.pricing.as_ref()),
        policies_enabled: d.policies_enabled,
        policy_count,
        visibility: d.visibility,
        status: d.status,
        owner_user_id: d.owner_user_id,
        owner_name: d.owner_name,
        requests: d.requests,
        metrics: d.metrics,
        menu_actions: d.menu_actions,
        owner_released_at_iso: d.owner_released_at_iso,
        owner_avatar_url: d.owner_avatar_url,
        moderation_status: d.moderation_status,
    }
}

pub async fn query_assets(db: &Database, user: &Document) -> Result<Vec<Asset>> {
    let viewer = asset_account(user);
    if viewer.is_empty() {
        return Ok(vec![]);
    }
    let rows: Vec<Document> = db
        .collection("assets")
        .find(doc! {"$or":[{"ownerUserId":viewer},{"status":"UR"}]})
        .sort(doc! {"updatedDate":-1})
        .await?
        .try_collect()
        .await?;
    let audience = AssetAudience::load(db, &rows, viewer).await?;
    let now = (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1000000) as i64;
    let mut result = Vec::new();
    for row in &rows {
        if text(row, "assetId").is_empty() {
            continue;
        }
        if text(row, "status") == "UR" {
            if !audience.menu(row, viewer).iter().any(|a| a == "takeOver") {
                continue;
            }
        } else if suppressed_asset(row) && !asset_moderated(row) {
            continue;
        }
        result.push(asset_card(audience.detail(row, viewer, now)?));
    }
    Ok(result)
}

pub async fn moderation_detail(db: &Database, id: &str) -> Result<Option<AssetDetail>> {
    let Some(row) = db
        .collection::<Document>("assets")
        .find_one(doc! {"assetId":id})
        .await?
    else {
        return Ok(None);
    };
    let now = (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1000000) as i64;
    AssetAudience::default()
        .detail(&row, text(&row, "ownerUserId"), now)
        .map(Some)
}
