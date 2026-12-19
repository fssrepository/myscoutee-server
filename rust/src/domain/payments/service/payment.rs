use super::{
    event_checkout_basket::{save_basket, text},
    event_checkout_pricing::reprice_checkout,
    payment_provider::available_providers,
    payment_simulator_registration_client::simulator_provider,
    saved_payment_methods::provider_id,
};
use crate::domain::{
    events::dto::events_dtos::{CheckoutRequest, CheckoutSession},
    payments::api::service_slot_pricing::money,
};
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{self, Document, doc, oid::ObjectId},
    error::Error,
};
use myscoutee_base::common::{distinct_ids, first_non_blank, iso};
use time::OffsetDateTime;
use uuid::Uuid;

#[derive(Debug)]
pub enum PaymentError {
    Status(StatusCode),
    ProviderChanged(StatusCode, Option<String>),
}
impl From<StatusCode> for PaymentError {
    fn from(status: StatusCode) -> Self {
        Self::Status(status)
    }
}
impl From<Error> for PaymentError {
    fn from(_: Error) -> Self {
        Self::Status(StatusCode::SERVICE_UNAVAILABLE)
    }
}
pub(super) async fn resolve_payment_provider(
    db: &Database,
    demo: bool,
    requested: &str,
) -> Result<String, PaymentError> {
    let requested = requested.trim();
    let active = if demo
        && std::env::var("PAYMENT_SIMULATOR_ENABLED").is_ok_and(|v| v.eq_ignore_ascii_case("true"))
    {
        simulator_provider(true)
            .await?
            .ok_or(PaymentError::ProviderChanged(StatusCode::BAD_REQUEST, None))?
    } else {
        let id = provider_id(db)
            .await?
            .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
        if id.is_empty() && !requested.is_empty() {
            return Err(PaymentError::ProviderChanged(StatusCode::BAD_REQUEST, None));
        }
        available_providers(db.clone())
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        id
    };
    if !matches!(active.as_str(), "stripe" | "barion") {
        return Err(StatusCode::SERVICE_UNAVAILABLE.into());
    }
    if !requested.is_empty() && !active.eq_ignore_ascii_case(requested) {
        return Err(PaymentError::ProviderChanged(
            StatusCode::BAD_REQUEST,
            Some(active),
        ));
    }
    Ok(active)
}

async fn payment_recipient(db: &Database, source: &str) -> mongodb::error::Result<Option<String>> {
    let mut rows = db
        .collection::<Document>("events")
        .find(doc! {"sourceId":source})
        .projection(doc! {"organizerUserId":1,"creatorUserId":1,"ownerUserId":1})
        .await?;
    while let Some(row) = rows.try_next().await? {
        if let Some(id) = first_non_blank([
            text(&row, "organizerUserId"),
            text(&row, "creatorUserId"),
            text(&row, "ownerUserId"),
        ]) {
            return Ok(Some(id.to_owned()));
        }
    }
    for asset in distinct_ids([source, source.rsplit(':').next().unwrap_or_default()]) {
        if let Some(row) = db
            .collection::<Document>("assets")
            .find_one(doc! {"assetId":asset})
            .projection(doc! {"ownerUserId":1})
            .await?
        {
            let id = text(&row, "ownerUserId");
            if !id.is_empty() {
                return Ok(Some(id.to_owned()));
            }
        }
    }
    Ok(None)
}
pub(super) fn currency(code: &str) -> String {
    first_non_blank([code]).unwrap_or("USD").to_uppercase()
}
async fn payment_document(
    db: &Database,
    req: &CheckoutRequest,
    provider: &str,
) -> mongodb::error::Result<Document> {
    let recipient = payment_recipient(db, &req.source_id).await?;
    let mut row = doc! {"_id":ObjectId::new(),"version":0_i64,"userId":&req.user_id,"sourceId":&req.source_id,"provider":provider,
    "amount":money(req.total_amount),"currency":currency(&req.currency),
    "optionalSubEventIds":req.optional_sub_event_ids.clone(),"acceptedPolicyIds":req.accepted_policy_ids.clone(),"basketItems":bson::to_bson(&req.basket_items)?,"pricingSummaryRows":bson::to_bson(&req.pricing_summary_rows)?,"lineItems":bson::to_bson(&req.line_items)?,"appliedPromoCodes":bson::to_bson(&req.applied_promo_codes)?,
    "auditKind":"payment","revisionNumber":0,"bookingStatus":"initiated","refundStatus":"none","processedGatewayEventIds":[],"createdDate":iso(OffsetDateTime::now_utc())};
    for (k, v) in [
        ("recipientUserId", recipient.as_deref().unwrap_or_default()),
        ("paymentMethodId", &req.payment_method_id),
        ("slotSourceId", &req.slot_source_id),
    ] {
        if !v.trim().is_empty() {
            row.insert(k, v.trim());
        }
    }
    Ok(row)
}

async fn save_payment_basket(
    db: &Database,
    user: &Document,
    req: &mut CheckoutRequest,
    state: &str,
    session: &str,
) -> Result<(), PaymentError> {
    req.checkout_state = state.to_owned();
    for item in req.basket_items.iter_mut().flatten() {
        item.status = state.to_owned();
        item.checkout_session_id = session.to_owned();
    }
    save_basket(db, user, req).await?;
    Ok(())
}

pub async fn checkout(
    db: &Database,
    user: &Document,
    demo: bool,
    input: CheckoutRequest,
    requested: &str,
) -> Result<CheckoutSession, PaymentError> {
    let mut req = reprice_checkout(db, user, input).await?;
    let (provider, gateway) = configured_provider(db, demo, requested).await?;
    let session = CheckoutSession {
        id: format!(
            "{}_{}",
            if gateway { "pay" } else { "dummy" },
            Uuid::new_v4()
        ),
        provider: if gateway {
            provider.clone()
        } else {
            "dummy".to_owned()
        },
        mode: if gateway { "gateway" } else { "dummy" }.to_owned(),
        status: if gateway { "pending" } else { "approved" }.to_owned(),
        amount: req.total_amount,
        currency: currency(&req.currency),
        payment_url: None,
    };
    let mut payment = payment_document(db, &req, &provider).await?;
    payment.insert("checkoutSessionId", &session.id);
    payment.insert("status", &session.status);
    if !gateway {
        payment.insert("gatewaySessionId", &session.id);
    }
    save_payment(db, user, &mut payment, false).await?;
    save_payment_basket(db, user, &mut req, "confirmed", &session.id).await?;
    Ok(session)
}

use super::payment_euro::euro_snapshot;
use crate::domain::payments::repository::affiliate_revenue::{self, Contribution};
use myscoutee_base::common::mongo_id;

async fn configured_provider(
    db: &Database,
    demo: bool,
    requested: &str,
) -> Result<(String, bool), PaymentError> {
    match std::env::var("PAYMENT_ENABLE_PAY")
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "true" => Ok((resolve_payment_provider(db, demo, requested).await?, true)),
        "" | "false" => Ok((
            first_non_blank([requested])
                .unwrap_or("stripe")
                .to_ascii_lowercase(),
            false,
        )),
        _ => Err(StatusCode::SERVICE_UNAVAILABLE.into()),
    }
}
pub(super) fn payment_amount(row: &Document, key: &str) -> f64 {
    money(stored_amount(row, key).unwrap_or_default().max(0.))
}
pub(super) async fn persist_payment(
    db: &Database,
    payment: &mut Document,
    existing: bool,
) -> Result<(), PaymentError> {
    let payments = db.collection::<Document>("payments");
    if !existing {
        payment.insert("version", 0_i64);
    }
    if existing {
        let filter =
            doc! {"_id":payment.get("_id").cloned(),"version":payment.get("version").cloned()};
        let version = super::payment_euro::number(payment, "version") + 1;
        payment.insert("version", version);
        let result = payments.replace_one(filter, &*payment).await?;
        if result.matched_count != 1 {
            return Err(StatusCode::CONFLICT.into());
        }
    } else if let Err(e) = payments.insert_one(&*payment).await {
        use mongodb::error::{ErrorKind, WriteFailure};
        if matches!(e.kind.as_ref(),ErrorKind::Write(WriteFailure::WriteError(w)) if w.code==11000)
        {
            return Err(StatusCode::CONFLICT.into());
        }
        return Err(e.into());
    }
    Ok(())
}
pub(super) async fn save_payment(
    db: &Database,
    user: &Document,
    payment: &mut Document,
    existing: bool,
) -> Result<(), PaymentError> {
    let currency = text(payment, "currency").to_owned();
    let uid = text(payment, "userId").to_owned();
    let primary = text(payment, "auditKind") == "payment";
    let status = text(payment, "status").to_owned();
    let previous = payment_amount(payment, "accountedSpentAmount");
    let mut total = 0.;
    let settled = matches!(
        status.as_str(),
        "approved" | "captured" | "partially_refunded" | "refunded"
    );
    let refunded = payment_amount(payment, "refundedAmount");
    let released_refund = status == "released"
        && (refunded > 0.
            || payment
                .get_array("processedGatewayEventIds")
                .is_ok_and(|v| {
                    v.iter()
                        .filter_map(|s| s.as_str())
                        .any(|s| s.starts_with("operation:refund-request:"))
                }));
    if primary && (settled || status == "authorized" || released_refund) {
        total = payment_amount(payment, "amount");
        if payment.get_document("euro").is_err()
            && (status != "released" || refunded > 0.)
            && let Some(day) = first_non_blank([
                text(payment, "capturedAtIso"),
                text(payment, "gatewayApprovedAtIso"),
                text(payment, "createdDate"),
            ])
            .and_then(payment_time)
            && let Some(snapshot) = euro_snapshot(
                db,
                user,
                total,
                &currency,
                day.to_offset(time::UtcOffset::UTC).date(),
            )
            .await
        {
            payment.insert("euro", snapshot);
        }
    }
    if primary
        && !text(payment, "refundedAtIso").is_empty()
        && let Ok(euro) = payment.get_document_mut("euro")
    {
        super::payment_euro::apply_euro_refund(euro, total.min(refunded));
    }
    payment.insert("accountedSpentAmount", total);
    let cash = text(payment, "provider").eq_ignore_ascii_case("cash");
    if primary && payment.get_bool("affiliateAttributionResolved") != Ok(true) {
        payment.remove("affiliateOwnerUserId");
        if !cash
            && let Some(registration) = db
                .collection::<Document>("affiliateRegistrations")
                .find_one(doc! {"_id":mongo_id::value(&uid)})
                .projection(doc! {"referrerUserId":1})
                .await?
        {
            let owner = text(&registration, "referrerUserId");
            if !owner.is_empty() {
                payment.insert("affiliateOwnerUserId", owner);
            }
        }
        payment.insert("affiliateAttributionResolved", true);
    }
    let owner = text(payment, "affiliateOwnerUserId").to_owned();
    if primary {
        payment.insert("affiliateRevenuePending", !owner.is_empty());
    }
    let payments = db.collection::<Document>("payments");
    let id = payment_id(payment);
    persist_payment(db, payment, existing).await?;
    let version = super::payment_euro::number(payment, "version");
    if currency.len() != 3 || !currency.bytes().all(|b| b.is_ascii_uppercase()) {
        return Ok(());
    }
    if primary && !owner.is_empty() {
        let gross = if settled && !cash {
            (total * 100.).round() as i64
        } else {
            0
        };
        let contribution = Contribution {
            owner: &owner,
            payment_id: &id,
            version,
            currency: &currency,
            gross,
            refunded: if text(payment, "refundedAtIso").is_empty() {
                0
            } else {
                gross.min((refunded * 100.).round() as i64)
            },
            bookings: i64::from(gross > 0 && text(payment, "fulfillmentKind") == "event_join"),
        };
        if affiliate_revenue::record(db, contribution).await.is_ok() {
            let _ = payments
                .update_one(
                    doc! {"_id":payment.get("_id").cloned(),"version":version},
                    doc! {"$set":{"affiliateRevenuePending":false}},
                )
                .await;
        }
    }
    project_payment_delta(
        db,
        &uid,
        text(payment, "recipientUserId"),
        &currency,
        total - previous,
    )
    .await
}
pub(super) async fn project_payment_delta(
    db: &Database,
    uid: &str,
    recipient: &str,
    currency: &str,
    amount: f64,
) -> Result<(), PaymentError> {
    if currency.len() != 3 || !currency.bytes().all(|b| b.is_ascii_uppercase()) {
        return Ok(());
    }
    let delta = money(amount);
    if delta.abs() < 0.005 {
        return Ok(());
    }
    for (field, id) in [
        ("paymentSpentTotals", uid),
        ("paymentIncomeTotals", recipient),
    ] {
        if id.is_empty() {
            continue;
        }
        db.collection::<Document>("users").update_one(doc!{"userId":id},doc!{"$inc":{format!("{field}.{currency}"):delta,format!("paymentAllTotals.{currency}"):delta}}).await?;
    }
    Ok(())
}

use super::{
    event_checkout_basket::stored_amount,
    payment_refund_calculator::{payment_refund_preview, payment_time},
};
use crate::{
    common::dto::shared_dtos::PricingCancellationPolicy,
    domain::events::dto::events_dtos::{CheckoutBasketItem, CheckoutLineItem, PricingSummaryRow},
};
use serde_json::{Value, json};

pub(super) async fn payment_by_session(
    db: &Database,
    id: &str,
) -> mongodb::error::Result<Option<Document>> {
    let id = id.trim();
    if id.is_empty() {
        return Ok(None);
    }
    let payments = db.collection::<Document>("payments");
    for key in [
        "gatewaySessionId",
        "gatewayAuthorizationId",
        "checkoutSessionId",
        "_id",
    ] {
        let value = if key == "_id" {
            mongo_id::value(id)
        } else {
            bson::Bson::String(id.to_owned())
        };
        if let Some(row) = payments.find_one(doc! {key:value}).await? {
            return Ok(Some(row));
        }
    }
    Ok(None)
}
pub(super) fn payment_id(row: &Document) -> String {
    row.get_object_id("_id")
        .map(|id| id.to_hex())
        .unwrap_or_else(|_| text(row, "_id").to_owned())
}
fn revision_rank(row: &Document) -> (i64, Option<i128>) {
    (
        myscoutee_base::domain::accounts::count(row, "revisionNumber"),
        payment_time(text(row, "createdDate"))
            .map(|d| d.unix_timestamp_nanos().div_euclid(1000000)),
    )
}
pub(super) fn revision_root(anchor: &Document) -> String {
    first_non_blank([
        text(anchor, "revisionRootSessionId"),
        text(anchor, "checkoutSessionId"),
        text(anchor, "gatewaySessionId"),
    ])
    .map(str::to_owned)
    .unwrap_or_else(|| payment_id(anchor))
}
pub(super) async fn latest_revision(
    db: &Database,
    anchor: Document,
) -> mongodb::error::Result<Document> {
    let root = revision_root(&anchor);
    if root.is_empty() {
        return Ok(anchor);
    }
    let mut rows=db.collection::<Document>("payments").find(doc!{"revisionRootSessionId":root,"userId":text(&anchor,"userId"),"sourceId":text(&anchor,"sourceId")})
 .sort(doc!{"revisionNumber":-1,"createdDate":-1}).await?;
    let mut best = None;
    while let Some(row) = rows.try_next().await? {
        if best
            .as_ref()
            .is_none_or(|old| revision_rank(&row) > revision_rank(old))
        {
            best = Some(row);
        }
    }
    Ok(best.unwrap_or(anchor))
}
pub(super) fn audit_entries<T: serde::de::DeserializeOwned>(
    row: &Document,
    key: &str,
) -> mongodb::error::Result<Vec<T>> {
    row.get_array(key)
        .into_iter()
        .flatten()
        .filter_map(bson::Bson::as_document)
        .map(|d| Ok(bson::from_document(d.clone())?))
        .collect()
}
pub async fn payment_audit(
    db: &Database,
    uid: &str,
    source: &str,
    session: &str,
) -> mongodb::error::Result<Option<Value>> {
    let uid = uid.trim();
    let source = source.trim();
    if uid.is_empty() || source.is_empty() {
        return Ok(None);
    }
    let Some(anchor) = payment_by_session(db, session)
        .await?
        .filter(|p| text(p, "userId") == uid && text(p, "sourceId") == source)
    else {
        return Ok(None);
    };
    let row = latest_revision(db, anchor).await?;
    let policy: Option<PricingCancellationPolicy> = row
        .get_document("cancellationPolicy")
        .ok()
        .map(|d| bson::from_document(d.clone()))
        .transpose()?;
    let items: Vec<CheckoutBasketItem> = audit_entries(&row, "basketItems")?;
    let prices: Vec<PricingSummaryRow> = audit_entries(&row, "pricingSummaryRows")?;
    let lines: Vec<CheckoutLineItem> = audit_entries(&row, "lineItems")?;
    let preview = payment_refund_preview(&row, policy.as_ref(), OffsetDateTime::now_utc(), true);
    let mut result = json!({"id":payment_id(&row),"auditKind":first_non_blank([text(&row,"auditKind")]).unwrap_or("payment"),"revisionNumber":revision_rank(&row).0,
 "amount":money(stored_amount(&row,"amount").unwrap_or_default()),"currency":currency(text(&row,"currency")),"basketItems":items,"pricingSummaryRows":prices,
 "lineItems":lines,"createdAtIso":row.get_str("createdDate").ok(),"cancellationPolicy":policy,"refundPreview":preview});
    for key in [
        "userId",
        "sourceId",
        "checkoutSessionId",
        "provider",
        "status",
        "bookingStatus",
        "adjustmentAmount",
        "bookingQuantity",
        "supersedesPaymentId",
        "joinedAtIso",
        "bookingStartAtIso",
        "bookingEndAtIso",
    ] {
        result[key] = json!(row.get(key));
    }
    Ok(Some(result))
}

use super::{
    deployment_payment_credential_resolver::resolve_gateway, payment_gateway::AuthorizationResult,
};
async fn prepare_authorization(
    db: &Database,
    demo: bool,
    provider: &str,
    req: &CheckoutRequest,
    id: &str,
    reference: &str,
) -> Result<AuthorizationResult, PaymentError> {
    let processor = resolve_gateway(db, demo, provider, true).await?;
    Ok(match provider {
        "stripe" => processor.stripe_prepare(req, id, reference).await?,
        "barion" => processor.barion_prepare(req, id, reference).await?,
        _ => return Err(StatusCode::SERVICE_UNAVAILABLE.into()),
    })
}

fn compatible_payment(row: &Document, req: &CheckoutRequest) -> bool {
    for (key, expected) in [
        ("userId", &req.user_id),
        ("sourceId", &req.source_id),
        ("currency", &currency(&req.currency)),
    ] {
        let actual = text(row, key);
        if !actual.is_empty() && !expected.is_empty() && actual != expected {
            return false;
        }
    }
    payment_amount(row, "amount") == money(req.total_amount)
}
pub async fn pay(
    db: &Database,
    user: &Document,
    demo: bool,
    input: CheckoutRequest,
    id: &str,
    requested: &str,
) -> Result<CheckoutSession, PaymentError> {
    let id = id.trim();
    let (provider, enabled) = configured_provider(db, demo, requested).await?;
    let original = payment_by_session(db, id).await?;
    let mut req = reprice_checkout(db, user, input).await?;
    if original
        .as_ref()
        .is_some_and(|p| !compatible_payment(p, &req))
    {
        return Err(StatusCode::CONFLICT.into());
    }
    let existing = original.is_some();
    let row = payment_document(db, &req, &provider).await?;
    let mut payment = if let Some(mut payment) = original {
        for key in ["paymentMethodId", "slotSourceId"] {
            payment.remove(key);
        }
        for (k, v) in row {
            match k.as_str() {
                "_id" | "version" | "processedGatewayEventIds" => continue,
                "bookingStatus" | "createdDate" | "refundStatus" | "recipientUserId"
                | "revisionNumber" | "auditKind"
                    if payment.get(&k).is_some_and(|v| {
                        !matches!(v, bson::Bson::Null) && v.as_str() != Some("")
                    }) =>
                {
                    continue;
                }
                _ => {
                    payment.insert(k, v);
                }
            }
        }
        payment
    } else {
        row
    };
    let session = if enabled {
        if id.is_empty() {
            return Err(StatusCode::BAD_REQUEST.into());
        }
        let result = prepare_authorization(db, demo, &provider, &req, id, "").await?;
        let state = match result.status {
            "customer_action_required" => "requires_action",
            "authorized" | "captured" | "released" | "expired" | "failed" => result.status,
            _ => "pending",
        };
        CheckoutSession {
            id: result.checkout_id,
            provider: result.provider.into(),
            mode: "gateway".into(),
            status: state.into(),
            amount: result.amount,
            currency: result.currency,
            payment_url: (!result.action_url.is_empty()).then_some(result.action_url),
        }
    } else {
        CheckoutSession {
            id: if id.is_empty() {
                format!("dummy_{}", Uuid::new_v4())
            } else {
                id.into()
            },
            provider: "dummy".into(),
            mode: "dummy".into(),
            status: "approved".into(),
            amount: req.total_amount,
            currency: currency(&req.currency),
            payment_url: None,
        }
    };
    if text(&payment, "checkoutSessionId").is_empty() && !id.is_empty() {
        payment.insert("checkoutSessionId", id);
    }
    payment.insert("gatewaySessionId", &session.id);
    payment.insert("status", &session.status);
    save_payment(db, user, &mut payment, existing).await?;
    save_payment_basket(
        db,
        user,
        &mut req,
        "pay",
        text(&payment, "checkoutSessionId"),
    )
    .await?;
    Ok(session)
}

use super::{
    event_checkout_basket::update_basket_state,
    saved_payment_methods::{card_lock, user_card},
};
use crate::domain::events::dto::events_dtos::CheckoutStateChange;
use myscoutee_base::domain::accounts::profile_strings;

async fn reusable_authorization(
    db: &Database,
    req: &CheckoutRequest,
    provider: &str,
    kind: &str,
) -> Result<Option<Document>, PaymentError> {
    let mut filter = doc! {"userId":&req.user_id,"sourceId":&req.source_id,"fulfillmentKind":kind,"status":{"$in":["authorization_pending","customer_action_required","authorized","captured"]},"fulfillmentStatus":{"$ne":"failed"},"bookingStatus":{"$ne":"cancelled"}};
    if !provider.is_empty() {
        filter.insert("provider", provider);
    }
    let mut cursor = db.collection::<Document>("payments").find(filter).await?;
    let mut found = None;
    let mut latest = 0;
    while let Some(row) = cursor.try_next().await? {
        if !matches!(text(&row, "auditKind"), "" | "payment")
            || text(&row, "paymentMethodId") != req.payment_method_id.trim()
            || text(&row, "slotSourceId") != req.slot_source_id.trim()
            || currency(text(&row, "currency")) != currency(&req.currency)
            || payment_amount(&row, "amount") != money(req.total_amount)
        {
            continue;
        }
        let stamp = payment_time(text(&row, "createdDate"))
            .map_or(0, |t| t.unix_timestamp_nanos().div_euclid(1_000_000));
        if found.is_none() || stamp > latest {
            found = Some(row);
            latest = stamp
        }
    }
    Ok(found)
}
fn authorization_session(row: &Document) -> CheckoutSession {
    let status = match text(row, "status") {
        "customer_action_required" => "requires_action",
        status => status,
    };
    let url = text(row, "gatewayActionUrl");
    CheckoutSession {
        id: text(row, "checkoutSessionId").into(),
        provider: text(row, "provider").into(),
        mode: "gateway".into(),
        status: status.into(),
        amount: payment_amount(row, "amount"),
        currency: currency(text(row, "currency")),
        payment_url: (!url.is_empty()).then(|| url.to_owned()),
    }
}
async fn reuse_authorization(
    db: &Database,
    user: &Document,
    req: &mut CheckoutRequest,
    row: &Document,
) -> Result<CheckoutSession, PaymentError> {
    save_payment_basket(db, user, req, "pay", text(row, "checkoutSessionId")).await?;
    Ok(authorization_session(row))
}

pub async fn authorize_checkout(
    db: &Database,
    user: &Document,
    demo: bool,
    input: CheckoutRequest,
    requested: &str,
    started: &str,
    kind: &str,
) -> Result<CheckoutSession, PaymentError> {
    let mut req = reprice_checkout(db, user, input).await?;
    let _lock = card_lock(&req.user_id).lock().await;
    let started = started.trim();
    if !started.is_empty()
        && let Some(row) = reusable_authorization(db, &req, "", kind).await?
        && (text(&row, "checkoutSessionId") == started
            || text(&row, "gatewaySessionId") == started
            || payment_id(&row) == started)
    {
        return reuse_authorization(db, user, &mut req, &row).await;
    }
    let (provider, enabled) = configured_provider(db, demo, requested).await?;
    let card = user_card(db, &req.user_id, &req.payment_method_id, true).await?;
    if enabled && !provider.eq_ignore_ascii_case(text(&card, "provider")) {
        return Err(PaymentError::ProviderChanged(
            StatusCode::CONFLICT,
            Some(provider),
        ));
    }
    if enabled && let Some(row) = reusable_authorization(db, &req, &provider, kind).await? {
        return reuse_authorization(db, user, &mut req, &row).await;
    }
    let mut payment = payment_document(db, &req, &provider).await?;
    payment.insert("fulfillmentKind", kind);
    if !enabled {
        let id = format!("dummy_{}", Uuid::new_v4());
        payment.insert("checkoutSessionId", &id);
        payment.insert("gatewaySessionId", &id);
        payment.insert("status", "approved");
        payment.insert("fulfillmentStatus", "succeeded");
        save_payment(db, user, &mut payment, false).await?;
        save_payment_basket(db, user, &mut req, "pay", &id).await?;
        return Ok(CheckoutSession {
            id,
            provider: "dummy".into(),
            mode: "dummy".into(),
            status: "approved".into(),
            amount: req.total_amount,
            currency: currency(&req.currency),
            payment_url: None,
        });
    }
    let reference = text(&card, "providerPaymentMethodRef");
    if reference.is_empty() {
        return Err(StatusCode::CONFLICT.into());
    }
    let id = format!("pay_{}", Uuid::new_v4());
    payment.insert("checkoutSessionId", &id);
    payment.insert("status", "authorization_pending");
    payment.insert("fulfillmentStatus", "pending");
    save_payment(db, user, &mut payment, false).await?;
    let result = async {
        update_basket_state(
            db,
            user,
            &CheckoutStateChange {
                source_id: Some(req.source_id.clone()),
                checkout_state: Some("pay".into()),
                result_state: Some("pending".into()),
                checkout_session_id: Some(id.clone()),
            },
        )
        .await?;
        let result = prepare_authorization(db, demo, &provider, &req, &id, reference).await?;
        let transition = apply_gateway_authorization(db, Some(user), &id, &result, "").await?;
        Ok(authorization_session(&transition.payment))
    }
    .await;
    if result.is_err() {
        payment.insert("status", "failed");
        payment.insert("failedAtIso", iso(OffsetDateTime::now_utc()));
        payment.insert("fulfillmentStatus", "failed");
        payment.insert("lastGatewayError", "Payment provider failure.");
        // A callback that already advanced this version wins over a late request failure.
        save_payment(db, user, &mut payment, true).await?;
    }
    result
}

pub(super) struct GatewayTransition {
    pub payment: Document,
    pub newly_authorized: bool,
    pub duplicate: bool,
}
async fn gateway_payment(
    db: &Database,
    internal: &str,
    result: &AuthorizationResult,
) -> Result<Document, PaymentError> {
    let col = db.collection::<Document>("payments");
    for (field, id) in [
        ("checkoutSessionId", internal),
        ("_id", internal),
        ("gatewayAuthorizationId", &result.authorization_id),
        ("gatewaySessionId", &result.checkout_id),
    ] {
        if id.is_empty() {
            continue;
        }
        let value = if field == "_id" {
            mongo_id::value(id)
        } else {
            bson::Bson::String(id.into())
        };
        if let Some(row) = col.find_one(doc! {field:value}).await? {
            return Ok(row);
        }
    }
    Err(StatusCode::NOT_FOUND.into())
}

fn allowed_gateway_transition(prior: &str, next: &str) -> bool {
    if prior == next {
        return true;
    }
    match prior {
        "captured" | "released" | "expired" => false,
        "authorized" => matches!(next, "captured" | "released" | "expired" | "failed"),
        "customer_action_required" => matches!(
            next,
            "authorization_pending" | "authorized" | "captured" | "expired" | "failed"
        ),
        "failed" => matches!(
            next,
            "authorization_pending"
                | "customer_action_required"
                | "authorized"
                | "captured"
                | "expired"
        ),
        _ => true,
    }
}
pub(super) async fn apply_gateway_authorization(
    db: &Database,
    user: Option<&Document>,
    internal: &str,
    result: &AuthorizationResult,
    event_id: &str,
) -> Result<GatewayTransition, PaymentError> {
    for _ in 0..3 {
        let mut row = gateway_payment(db, internal.trim(), result).await?;
        let expected = payment_amount(&row, "amount");
        let exact = matches!(
            result.status,
            "payment_method_ready"
                | "authorization_pending"
                | "customer_action_required"
                | "authorized"
        );
        if text(&row, "provider") != result.provider
            || currency(text(&row, "currency")) != currency(&result.currency)
            || result.amount < 0.
            || result.amount > expected
            || exact && result.amount != expected
        {
            return Err(StatusCode::CONFLICT.into());
        }
        let auth = text(&row, "gatewayAuthorizationId");
        if !auth.is_empty()
            && !result.authorization_id.is_empty()
            && auth != result.authorization_id
        {
            return Err(StatusCode::CONFLICT.into());
        }
        let prior = text(&row, "status");
        let same = if result.authorization_id.is_empty() {
            !result.checkout_id.is_empty() && result.checkout_id == text(&row, "gatewaySessionId")
        } else {
            result.authorization_id == auth
        };
        let mut ids = profile_strings(&row, "processedGatewayEventIds");
        if !event_id.is_empty() && ids.iter().any(|id| id == event_id)
            || event_id.is_empty()
                && same
                && (prior == result.status || prior == "captured" && result.status == "authorized")
            || !allowed_gateway_transition(prior, result.status)
        {
            return Ok(GatewayTransition {
                payment: row,
                newly_authorized: false,
                duplicate: true,
            });
        }
        let newly_authorized = result.status == "authorized" && prior != "authorized";
        if !event_id.is_empty() {
            ids.push(event_id.into());
            ids.drain(..ids.len().saturating_sub(100));
            row.insert("processedGatewayEventIds", ids);
        }
        if !result.checkout_id.is_empty() {
            row.insert("gatewaySessionId", &result.checkout_id);
        }
        if !result.authorization_id.is_empty() {
            row.insert("gatewayAuthorizationId", &result.authorization_id);
        }
        row.insert("status", result.status);
        row.insert("gatewayStatus", &result.provider_status);
        for (k, v) in [
            ("gatewayActionUrl", &result.action_url),
            ("authorizationExpiresAtIso", &result.capture_before_iso),
        ] {
            if v.trim().is_empty() {
                row.remove(k);
            } else {
                row.insert(k, v.trim());
            }
        }
        let stamp = match result.status {
            "authorized" => "gatewayApprovedAtIso",
            "captured" => "capturedAtIso",
            "released" => "releasedAtIso",
            "expired" | "failed" => "failedAtIso",
            _ => "",
        };
        if !stamp.is_empty() && text(&row, stamp).is_empty() {
            row.insert(stamp, iso(OffsetDateTime::now_utc()));
        }
        let owner;
        let user = if let Some(user) = user {
            user
        } else {
            owner = db
                .collection::<Document>("users")
                .find_one(doc! {"userId":text(&row,"userId")})
                .projection(doc! {"workspaceGroupId":1})
                .await?
                .unwrap_or_default();
            &owner
        };
        match save_payment(db, user, &mut row, true).await {
            Err(PaymentError::Status(StatusCode::CONFLICT)) => continue,
            other => other?,
        }
        return Ok(GatewayTransition {
            payment: row,
            newly_authorized,
            duplicate: false,
        });
    }
    Err(StatusCode::CONFLICT.into())
}

pub(super) async fn finalize_pending_event_join(
    db: &Database,
    user: &Document,
    source: &str,
) -> mongodb::error::Result<()> {
    let Some(mut payment) =
        super::event_checkout_pay::latest_open_event_payment(db, text(user, "userId"), source)
            .await?
    else {
        return Ok(());
    };
    if text(&payment, "bookingStatus") == "joined" {
        return Ok(());
    }
    payment.insert("bookingStatus", "joined");
    payment.insert("joinedAtIso", iso(OffsetDateTime::now_utc()));
    if text(&payment, "refundStatus").is_empty() {
        payment.insert("refundStatus", "none");
    }
    save_payment(db, user, &mut payment, true)
        .await
        .map_err(|_| Error::custom("Unable to finalize pending event booking"))
}

pub(super) async fn payment_profile(
    db: &Database,
    payment: &Document,
) -> Result<Document, PaymentError> {
    Ok(db
        .collection::<Document>("users")
        .find_one(doc! {"userId":text(payment,"userId")})
        .projection(doc! {"workspaceGroupId":1})
        .await?
        .unwrap_or_default())
}
