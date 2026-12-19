use super::{
    deployment_payment_credential_resolver::resolve_gateway,
    event_checkout_basket::text,
    payment::{
        PaymentError, apply_gateway_authorization, payment_amount, payment_id, persist_payment,
        project_payment_delta, save_payment,
    },
};
use crate::domain::payments::api::service_slot_pricing::money;
use axum::http::StatusCode;
use mongodb::{
    Database,
    bson::{Document, doc},
};
use myscoutee_base::common::{first_non_blank, iso, mongo_id::value};
use time::OffsetDateTime;

type Refund<T> = Result<T, PaymentError>;

pub(super) async fn payment_record(db: &Database, id: &str) -> Refund<Document> {
    let id = id.trim();
    if id.is_empty() {
        return Err(StatusCode::BAD_REQUEST.into());
    }
    Ok(db
        .collection::<Document>("payments")
        .find_one(doc! {"_id":value(id)})
        .await?
        .ok_or(StatusCode::NOT_FOUND)?)
}
fn target_key(total: f64) -> i64 {
    (total * 100.).round() as i64
}
fn refund_history_id(payment: &Document, total: f64) -> String {
    let id = format!("refund:{}", payment_id(payment));
    if payment_amount(payment, "refundedAmount") > 0. {
        format!("{id}:{}", target_key(total))
    } else {
        id
    }
}
fn history_fields(row: &mut Document, payment: &Document) {
    for key in [
        "userId",
        "recipientUserId",
        "sourceId",
        "paymentMethodId",
        "provider",
        "receiptPayerName",
        "receiptRecipientName",
        "receiptNote",
        "fulfillmentKind",
        "fulfillmentStatus",
        "contextEventId",
        "contextSubEventId",
        "bookingStatus",
        "bookingStartAtIso",
        "bookingEndAtIso",
        "cancellationPolicy",
    ] {
        if let Some(v) = payment.get(key) {
            row.insert(key, v.clone());
        } else {
            row.remove(key);
        }
    }
    row.insert("auditKind", "refund");
    row.insert("supersedesPaymentId", payment_id(payment));
}
pub(super) async fn save_refund_history(
    db: &Database,
    payment: &Document,
) -> Refund<Option<Document>> {
    let mut amount = payment_amount(payment, "refundedAmount");
    let at = text(payment, "refundedAtIso");
    if amount <= 0. || at.is_empty() || payment_id(payment).is_empty() {
        return Ok(None);
    }
    let mut id = format!("refund:{}", payment_id(payment));
    let delta = payment_amount(payment, "gatewayRefundAmount");
    let target = payment_amount(payment, "gatewayRefundTargetAmount");
    if !text(payment, "gatewayRefundOperationKey").is_empty() && delta > 0. && target == amount {
        if target > delta {
            id = format!("{id}:{}", target_key(target))
        }
        amount = delta;
    }
    let previous = db
        .collection::<Document>("payments")
        .find_one(doc! {"_id":&id})
        .await?;
    let existing = previous.is_some();
    let mut history = previous.unwrap_or_else(|| doc! {"_id":id});
    if text(&history, "status") == "refunded" && payment_amount(&history, "amount") == amount {
        return Ok(Some(history));
    }
    let pending = text(&history, "refundRequestStatus") == "pending";
    let previous = payment_amount(&history, "accountedSpentAmount");
    history_fields(&mut history, payment);
    for key in [
        "gatewayRefundId",
        "gatewayRefundStatus",
        "gatewayRefundOperationKey",
        "gatewayRefundAmount",
        "gatewayRefundTargetAmount",
        "refundStatus",
        "refundRuleId",
        "refundNote",
        "refundRequestStatus",
        "refundRequestedAtIso",
        "refundRequestedByUserId",
        "refundReviewedAtIso",
        "refundReviewedByUserId",
    ] {
        if let Some(v) = payment.get(key) {
            history.insert(key, v.clone());
        }
    }
    let currency = first_non_blank([text(payment, "refundCurrency"), text(payment, "currency")])
        .unwrap_or("USD");
    history.insert("currency", currency);
    history.insert("refundCurrency", currency);
    history.insert("status", "refunded");
    history.insert("amount", amount);
    history.insert("refundedAmount", amount);
    history.insert("refundedAtIso", at);
    history.insert("accountedSpentAmount", amount);
    if text(&history, "createdDate").is_empty() {
        history.insert("createdDate", at);
    }
    if pending {
        history.insert("refundRequestStatus", "approved");
    }
    persist_payment(db, &mut history, existing).await?;
    let recipient = text(&history, "recipientUserId");
    if pending && !recipient.is_empty() {
        db.collection::<Document>("users")
            .update_one(
                doc! {"userId":recipient,"paymentRefundsPending":{"$gt":0}},
                doc! {"$inc":{"paymentRefundsPending":-1}},
            )
            .await?;
    }
    project_payment_delta(
        db,
        recipient,
        text(&history, "userId"),
        &currency.to_ascii_uppercase(),
        amount - previous,
    )
    .await?;
    Ok(Some(history))
}

async fn capture_refund_receipt(db: &Database, demo: bool, intent: &Document) -> Refund<()> {
    if text(intent, "gatewayRefundStatus") == "succeeded" {
        return Ok(());
    }
    let id = payment_id(intent);
    let provider = text(intent, "provider");
    let amount = payment_amount(intent, "gatewayRefundAmount");
    let authorization = text(intent, "gatewayAuthorizationId");
    let currency = text(intent, "currency");
    let key = text(intent, "gatewayRefundOperationKey");
    if amount <= 0. || authorization.is_empty() || key.is_empty() {
        return Err(StatusCode::CONFLICT.into());
    }
    let g = resolve_gateway(db, demo, provider, false).await?;
    let lookup = if text(intent, "gatewayRefundStatus") == "pending" {
        text(intent, "gatewayRefundId")
    } else {
        ""
    };
    let result = match provider {
        "stripe" => {
            g.stripe_refund(authorization, lookup, amount, currency, key)
                .await?
        }
        "barion" if lookup.is_empty() => {
            g.barion_refund(authorization, amount, currency, key)
                .await?
        }
        _ => return Err(StatusCode::SERVICE_UNAVAILABLE.into()),
    };
    if result.provider != provider
        || result.authorization_id != authorization
        || result.amount != amount
        || !result.currency.eq_ignore_ascii_case(currency)
    {
        return Err(StatusCode::CONFLICT.into());
    }
    for _ in 0..3 {
        let mut current = payment_record(db, &id).await?;
        if text(&current, "gatewayRefundOperationKey") != key {
            if result.status == "succeeded"
                && payment_amount(&current, "refundedAmount")
                    >= payment_amount(intent, "gatewayRefundTargetAmount")
            {
                return Ok(());
            }
            return Err(StatusCode::CONFLICT.into());
        }
        current.insert("gatewayRefundId", &result.refund_id);
        current.insert("gatewayRefundStatus", result.status);
        if result.status == "succeeded" {
            current.remove("lastGatewayError");
        } else {
            current.insert("lastGatewayError", &result.provider_status);
        }
        match persist_payment(db, &mut current, true).await {
            Err(PaymentError::Status(StatusCode::CONFLICT)) => continue,
            other => other?,
        }
        return match result.status {
            "succeeded" => Ok(()),
            "pending" => Err(StatusCode::SERVICE_UNAVAILABLE.into()),
            _ => Err(StatusCode::BAD_GATEWAY.into()),
        };
    }
    Err(StatusCode::CONFLICT.into())
}

fn set_refund_amount(row: &mut Document, amount: f64, currency: &str, at: &str) {
    let full = amount >= payment_amount(row, "amount");
    row.insert("refundStatus", if full { "full" } else { "partial" });
    row.insert("refundedAmount", amount);
    row.insert("refundCurrency", currency);
    row.insert("refundedAtIso", at);
}
async fn finish_captured_refund(
    db: &Database,
    user: &Document,
    demo: bool,
    intent: &Document,
    at: &str,
) -> Refund<Document> {
    let target = payment_amount(intent, "gatewayRefundTargetAmount");
    capture_refund_receipt(db, demo, intent).await?;
    for _ in 0..3 {
        let mut current = payment_record(db, &payment_id(intent)).await?;
        if payment_amount(&current, "refundedAmount") >= target {
            return Ok(current);
        }
        let currency = text(&current, "currency").to_owned();
        set_refund_amount(&mut current, target, &currency, at);
        match save_payment(db, user, &mut current, true).await {
            Err(PaymentError::Status(StatusCode::CONFLICT)) => continue,
            other => other?,
        }
        save_refund_history(db, &current).await?;
        return Ok(current);
    }
    Err(StatusCode::CONFLICT.into())
}
fn plan_refund(row: &mut Document, amount: f64) {
    let key = format!("refund-request:{}:{}", payment_id(row), target_key(amount));
    row.insert("gatewayRefundOperationKey", key);
    let delta = money(amount - payment_amount(row, "refundedAmount"));
    row.insert("gatewayRefundAmount", delta);
    row.insert("gatewayRefundTargetAmount", amount);
}
async fn settle_authorization(
    db: &Database,
    user: &Document,
    current: &Document,
    demo: bool,
    amount: f64,
    operation: &str,
) -> Refund<Document> {
    let provider = text(current, "provider");
    let auth = text(current, "gatewayAuthorizationId");
    let g = resolve_gateway(db, demo, provider, false).await?;
    let key = format!("{operation}:{}", payment_id(current));
    let paid = payment_amount(current, "amount");
    let (action, capture) = if amount < paid {
        ("capture", Some(money(paid - amount)))
    } else {
        ("cancel", None)
    };
    let result = if provider == "stripe" {
        g.stripe_intent("", auth, action, &key, capture).await?
    } else {
        g.barion_authorization(auth, action, &key, capture).await?
    };
    Ok(apply_gateway_authorization(
        db,
        Some(user),
        text(current, "checkoutSessionId"),
        &result,
        &format!("operation:{key}"),
    )
    .await?
    .payment)
}

pub(super) async fn approve_policy_refund(
    db: &Database,
    demo: bool,
    id: &str,
    at: &str,
    requested: f64,
    currency: &str,
    rule: &str,
    note: &str,
) -> Refund<Document> {
    let mut current = payment_record(db, id).await?;
    let paid = payment_amount(&current, "amount");
    let mut amount = money(paid.min(requested));
    if amount <= 0. {
        return Err(StatusCode::CONFLICT.into());
    }
    let now = iso(OffsetDateTime::now_utc());
    let at = first_non_blank([at]).unwrap_or(&now);
    let rule = first_non_blank([rule]).unwrap_or("owner-approved-request");
    let note = first_non_blank([note]).unwrap_or("Refund approved by the payment recipient.");
    let currency = first_non_blank([currency, text(&current, "currency")])
        .unwrap_or("USD")
        .to_owned();
    let user = super::payment::payment_profile(db, &current).await?;
    let refunded = payment_amount(&current, "refundedAmount");
    if refunded > 0. && payment_amount(&current, "gatewayRefundTargetAmount") <= refunded {
        save_refund_history(db, &current).await?;
    }
    if !text(&current, "gatewayRefundOperationKey").is_empty()
        && payment_amount(&current, "gatewayRefundTargetAmount") > refunded
    {
        current = finish_captured_refund(db, &user, demo, &current, at).await?;
    }
    if amount <= payment_amount(&current, "refundedAmount") {
        save_refund_history(db, &current).await?;
        return Ok(current);
    }
    let auth = text(&current, "gatewayAuthorizationId");
    let provider = text(&current, "provider");
    if !auth.is_empty() && !matches!(provider, "cash" | "bank-transfer" | "dummy") {
        match text(&current, "status") {
            "authorized" => {
                settle_authorization(db, &user, &current, demo, amount, "refund-request").await?;
            }
            "captured" | "partially_refunded" | "refunded" => {
                plan_refund(&mut current, amount);
                current.remove("gatewayRefundId");
                current.insert("gatewayRefundStatus", "requested");
                current.insert("refundRuleId", rule);
                current.insert("refundNote", note);
                persist_payment(db, &mut current, true).await?;
                return finish_captured_refund(db, &user, demo, &current, at).await;
            }
            _ => {}
        }
    }
    current = payment_record(db, id).await?;
    amount = amount.max(payment_amount(&current, "refundedAmount"));
    if payment_amount(&current, "gatewayRefundTargetAmount") != amount {
        plan_refund(&mut current, amount)
    }
    set_refund_amount(&mut current, amount, &currency, at);
    current.insert("refundRuleId", rule);
    current.insert("refundNote", note);
    save_payment(db, &user, &mut current, true).await?;
    save_refund_history(db, &current).await?;
    Ok(current)
}

use super::{
    payment_history::{history_mutation, history_preview, refundable},
    saved_payment_methods::card_lock,
};
use crate::domain::payments::api::service_slot_pricing::price_key;
use myscoutee_base::domain::notifications::{NotificationDelivery, NotificationIntent};
use serde_json::Value;
const CHANGED_TERMS: &str = "event-terms-changed";
const CHANGED_TERMS_NOTE: &str = "Changed event terms: full remaining refund.";

pub async fn request_refund(
    db: &Database,
    outbox: &impl NotificationDelivery,
    actor: &str,
    id: &str,
    changed_terms: bool,
) -> Refund<Value> {
    if actor.is_empty() {
        return Err(StatusCode::BAD_REQUEST.into());
    }
    let _guard = card_lock(id).lock().await;
    let payment = payment_record(db, id).await?;
    if text(&payment, "userId") != actor {
        return Err(StatusCode::FORBIDDEN.into());
    }
    let recipient = text(&payment, "recipientUserId");
    if recipient.is_empty()
        || recipient == actor
        || !refundable(&payment)
        || !matches!(text(&payment, "auditKind"), "" | "payment")
        || (changed_terms && payment.get_bool("eventChangeRefundEligible") != Ok(true))
    {
        return Err(StatusCode::CONFLICT.into());
    }
    let total = payment_amount(&payment, "amount");
    let remaining = (total - payment_amount(&payment, "refundedAmount")).max(0.);
    let history_id = if changed_terms {
        refund_history_id(&payment, total)
    } else {
        format!("refund:{}", payment_id(&payment))
    };
    if let Some(mut history) = db
        .collection::<Document>("payments")
        .find_one(doc! {"_id":&history_id})
        .await?
    {
        let state = text(&history, "refundRequestStatus").to_ascii_lowercase();
        if !matches!(state.as_str(), "pending" | "approved") {
            return Err(StatusCode::CONFLICT.into());
        }
        if changed_terms && state == "pending" && text(&history, "refundRuleId") != CHANGED_TERMS {
            history.insert("amount", remaining);
            history.insert("refundedAmount", remaining);
            history.insert("gatewayRefundTargetAmount", total);
            history.insert("refundRuleId", CHANGED_TERMS);
            history.insert("refundNote", CHANGED_TERMS_NOTE);
            persist_payment(db, &mut history, true).await?;
        }
        return history_mutation(db, actor, history).await;
    }
    let now = iso(OffsetDateTime::now_utc());
    let (amount, target, currency, rule, note) = if changed_terms {
        (
            remaining,
            total,
            text(&payment, "currency").to_owned(),
            Some(CHANGED_TERMS.to_owned()),
            CHANGED_TERMS_NOTE.to_owned(),
        )
    } else {
        let preview = history_preview(&payment, false)?;
        (
            preview.refundable_amount,
            preview.refundable_amount,
            preview.currency,
            preview.rule_id,
            preview.rule_description,
        )
    };
    if amount <= 0. {
        return Err(StatusCode::CONFLICT.into());
    }
    let mut history = doc! {"_id":history_id,"status":"refund_requested","amount":amount,"currency":&currency,
    "gatewayRefundTargetAmount":target,"refundedAmount":amount,"refundCurrency":&currency,
    "refundRuleId":rule,"refundNote":note,"refundRequestStatus":"pending","refundRequestedAtIso":&now,
    "refundRequestedByUserId":actor,"accountedSpentAmount":0.0,"createdDate":&now};
    history_fields(&mut history, &payment);
    persist_payment(db, &mut history, false).await?;
    db.collection::<Document>("users")
        .update_one(
            doc! {"userId":recipient},
            doc! {"$inc":{"paymentRefundsPending":1}},
        )
        .await?;
    notify_refund(db, outbox, &history, actor, recipient, false).await?;
    history_mutation(db, actor, history).await
}

pub(super) async fn complete_event_cancellation(
    db: &Database,
    demo: bool,
    payment: &Document,
    reason: &str,
) -> Refund<Document> {
    let mut refunded = approve_policy_refund(
        db,
        demo,
        &payment_id(payment),
        "",
        payment_amount(payment, "amount"),
        text(payment, "currency"),
        reason,
        "Event booking cancelled; full remaining amount returned.",
    )
    .await?;
    if text(&refunded, "bookingStatus") != "cancelled"
        || refunded
            .get("refundRequestedTargetAmount")
            .is_some_and(|v| !matches!(v, mongodb::bson::Bson::Null))
        || refunded.get_bool("eventChangeRefundEligible") == Ok(true)
    {
        refunded.insert("bookingStatus", "cancelled");
        refunded.insert("cancelledAtIso", iso(OffsetDateTime::now_utc()));
        refunded.insert("eventChangeRefundEligible", false);
        persist_payment(db, &mut refunded, true).await?;
    }
    Ok(refunded)
}

pub async fn approve_refund(
    db: &Database,
    outbox: &impl NotificationDelivery,
    actor: &str,
    id: &str,
    demo: bool,
) -> Refund<Value> {
    if actor.is_empty() {
        return Err(StatusCode::BAD_REQUEST.into());
    }
    let selected = payment_record(db, id).await?;
    let (primary, history_id) = if text(&selected, "auditKind") == "refund" {
        (
            text(&selected, "supersedesPaymentId").to_owned(),
            payment_id(&selected),
        )
    } else {
        (
            payment_id(&selected),
            format!("refund:{}", payment_id(&selected)),
        )
    };
    let _guard = card_lock(&primary).lock().await;
    let payment = payment_record(db, &primary).await?;
    if text(&payment, "recipientUserId") != actor {
        return Err(StatusCode::FORBIDDEN.into());
    }
    let request = db
        .collection::<Document>("payments")
        .find_one(doc! {"_id":history_id})
        .await?
        .ok_or(StatusCode::CONFLICT)?;
    match text(&request, "refundRequestStatus")
        .to_ascii_lowercase()
        .as_str()
    {
        "approved" => return history_mutation(db, actor, request).await,
        "pending" => {}
        _ => return Err(StatusCode::CONFLICT.into()),
    }
    let now = iso(OffsetDateTime::now_utc());
    let rule = text(&request, "refundRuleId");
    let refunded = if rule == CHANGED_TERMS {
        complete_event_cancellation(db, demo, &payment, rule).await?
    } else {
        approve_policy_refund(
            db,
            demo,
            &primary,
            &now,
            payment_amount(&request, "refundedAmount"),
            text(&request, "refundCurrency"),
            rule,
            text(&request, "refundNote"),
        )
        .await?
    };
    let mut history = save_refund_history(db, &refunded)
        .await?
        .ok_or(StatusCode::CONFLICT)?;
    history.insert("refundRequestStatus", "approved");
    history.insert("refundReviewedByUserId", actor);
    history.insert("refundReviewedAtIso", now);
    persist_payment(db, &mut history, true).await?;
    notify_refund(db, outbox, &history, actor, text(&refunded, "userId"), true).await?;
    history_mutation(db, actor, history).await
}

async fn notify_refund(
    db: &Database,
    outbox: &impl NotificationDelivery,
    row: &Document,
    actor: &str,
    recipient: &str,
    approved: bool,
) -> Refund<()> {
    let id = text(row, "supersedesPaymentId");
    let source = text(row, "sourceId");
    let (kind, title, body) = if approved {
        (
            "payment-refund-approved",
            "Refund approved",
            "The payment recipient approved your refund request.".to_owned(),
        )
    } else {
        (
            "payment-refund-requested",
            "Refund requested",
            format!("A payer requested a refund for {source}."),
        )
    };
    let mut payload = std::collections::BTreeMap::from([
        ("paymentId".into(), id.to_owned()),
        ("sourceId".into(), source.to_owned()),
        (
            "refundRequestStatus".into(),
            text(row, "refundRequestStatus").into(),
        ),
        (
            "refundAmount".into(),
            price_key(payment_amount(row, "refundedAmount")),
        ),
        ("refundCurrency".into(), text(row, "refundCurrency").into()),
        ("refundRuleId".into(), text(row, "refundRuleId").into()),
        (
            "notification_title_key".into(),
            format!("notification.kind.{kind}.title"),
        ),
        (
            "notification_message_key".into(),
            format!("notification.kind.{kind}.message"),
        ),
    ]);
    if let Some(profile) = db
        .collection::<Document>("users")
        .find_one(doc! {"userId":recipient})
        .projection(doc! {"workspaceGroupId":1})
        .await?
        && let Some(group) = first_non_blank([text(&profile, "workspaceGroupId")])
    {
        payload.insert("workspaceGroupId".into(), group.to_owned());
    }
    outbox
        .enqueue(&NotificationIntent {
            r#type: kind.into(),
            entity_type: "payment".into(),
            entity_id: id.into(),
            recipient_scope: "payment-participant".into(),
            recipient_user_ids: vec![recipient.into()],
            title: title.into(),
            body,
            click_url: "/game?payments=1".into(),
            icon_url: "/assets/logo/heart.webp".into(),
            badge_url: "/assets/logo/heart.webp".into(),
            tag: format!("{kind}-{id}"),
            payload,
            created_user: actor.into(),
        })
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(())
}

pub(super) async fn cancel_booking(
    db: &Database,
    user: &Document,
    mut payment: Document,
    start: &str,
    policy: Option<&mongodb::bson::Bson>,
    demo: bool,
) -> Refund<()> {
    use super::payment_history::history_preview;
    use crate::domain::payments::api::service_slot_pricing::price_key;
    if text(&payment, "bookingStatus") == "cancelled" || text(&payment, "refundStatus") == "full" {
        return Ok(());
    }
    let now = iso(OffsetDateTime::now_utc());
    let online = !matches!(
        text(&payment, "provider"),
        "cash" | "bank-transfer" | "dummy"
    );
    if text(&payment, "status") == "authorized"
        && online
        && !text(&payment, "gatewayAuthorizationId").is_empty()
    {
        payment = settle_authorization(
            db,
            user,
            &payment,
            demo,
            payment_amount(&payment, "amount"),
            "cancel-booking",
        )
        .await?;
        if text(&payment, "status") != "released" {
            return Err(StatusCode::BAD_GATEWAY.into());
        }
    }
    if matches!(text(&payment, "status"), "authorized" | "released") {
        let pending =
            (text(&payment, "status") == "authorized").then_some("Authorization release pending.");
        payment.extend(doc!{"bookingStatus":"cancelled","cancelledAtIso":now,"refundStatus":"none","refundedAmount":null,"refundedAtIso":null,"refundRuleId":null,"refundNote":pending});
        return save_payment(db, user, &mut payment, true).await;
    }
    let mut input = payment.clone();
    input.remove("fulfillmentKind");
    if text(&input, "bookingStartAtIso").is_empty() {
        input.insert("bookingStartAtIso", start);
    }
    if input.get_document("cancellationPolicy").is_err() {
        input.insert("cancellationPolicy", policy);
    }
    let preview = history_preview(&input, false)?;
    let amount = money(preview.refundable_amount);
    let note = if preview.paid_amount <= 0.0 {
        "This booking did not charge a paid amount.".to_string()
    } else if let Some(kind) = preview.refund_kind.as_deref() {
        let window = format!(
            "{} {}",
            preview.rule_offset_value.unwrap_or_default(),
            preview.rule_offset_unit.as_deref().unwrap_or_default()
        );
        let value = price_key(money(preview.refund_value.unwrap_or_default().max(0.0)));
        match kind {
            "full" => format!("Full refund when cancelled at least {window} before start."),
            "none" => format!("No refund within the {window} cancellation window."),
            "fixed_amount" => {
                format!("Refund {value} when cancelled at least {window} before start.")
            }
            _ => format!("Refund {value}% when cancelled at least {window} before start."),
        }
    } else if preview.no_policy {
        "No cancellation reimbursement policy was active for this booking.".into()
    } else {
        "This cancellation falls outside the configured reimbursement windows.".into()
    };
    let target = amount.max(payment_amount(&payment, "gatewayRefundTargetAmount"));
    if target > 0. {
        if online
            && matches!(text(&payment, "status"), "captured" | "partially_refunded")
            && text(&payment, "gatewayAuthorizationId").is_empty()
        {
            return Err(StatusCode::CONFLICT.into());
        }
        payment = approve_policy_refund(
            db,
            demo,
            &payment_id(&payment),
            &now,
            target,
            &preview.currency,
            preview.rule_id.as_deref().unwrap_or_default(),
            &note,
        )
        .await?;
    } else if payment_amount(&payment, "refundedAmount") == 0. {
        payment.extend(doc!{"refundedAmount":amount,"refundCurrency":preview.currency,"refundRuleId":preview.rule_id,"refundNote":note,"refundStatus":preview.status});
    }
    payment.extend(doc! {"bookingStatus":"cancelled","cancelledAtIso":now});
    save_payment(db, user, &mut payment, true).await
}

pub async fn cancel_event_booking(
    db: &Database,
    user: &Document,
    event: &Document,
    slot: &str,
    demo: bool,
) -> Refund<()> {
    use super::event_checkout_pay::latest_event_payment;
    use crate::domain::events::service::event_join::join_event_record;
    let uid = text(user, "userId");
    if uid == text(event, "creatorUserId") {
        return Ok(());
    }
    let Some(payment) = latest_event_payment(db, uid, text(event, "sourceId"), true).await? else {
        return Ok(());
    };
    let row = join_event_record(db, slot, true).await?.unwrap_or_default();
    let start =
        first_non_blank([text(&row, "startAtIso"), text(event, "startAtIso")]).unwrap_or_default();
    let policy = event
        .get_document("pricing")
        .ok()
        .and_then(|p| p.get("cancellationPolicy"));
    cancel_booking(db, user, payment, start, policy, demo).await
}
