use super::{
    event_checkout_basket::text,
    payment::{PaymentError, payment_amount, payment_id, save_payment},
    payment_history::{history_mutation, payment_participants},
    payment_refund::payment_record,
    saved_payment_methods::card_lock,
};
use crate::domain::payments::api::{currency::currency_digits, service_slot_pricing::money};
use axum::http::StatusCode;
use mongodb::{
    Database,
    bson::{Document, doc},
};
use myscoutee_base::{
    common::iso,
    domain::notifications::{NotificationDelivery, NotificationIntent},
};
use serde::Deserialize;
use serde_json::Value;
use time::OffsetDateTime;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CashReceiptRequest {
    request_id: String,
    payer_user_id: String,
    amount: f64,
    currency: String,
    note: Option<String>,
    method: Option<String>,
}

pub async fn record_cash_receipt(
    db: &Database,
    outbox: &impl NotificationDelivery,
    recipient: &str,
    req: CashReceiptRequest,
) -> Result<Value, PaymentError> {
    let payer = req.payer_user_id.trim();
    let method = req.method.as_deref().unwrap_or("cash");
    let note = req.note.as_deref().unwrap_or_default();
    if req.request_id.len() != 36
        || !req
            .request_id
            .bytes()
            .all(|b| b.is_ascii_hexdigit() || b == b'-')
        || currency_digits(&req.currency).is_none()
        || !req.amount.is_finite()
        || req.amount <= 0.
        || req.amount > 1e9
        || (money(req.amount) - req.amount).abs() > 0.000001
        || note.encode_utf16().count() > 1000
        || !matches!(method, "cash" | "bank-transfer")
        || recipient.is_empty()
        || payer.is_empty()
        || payer == recipient
    {
        return Err(StatusCode::BAD_REQUEST.into());
    }
    let users = payment_participants(db, vec![payer, recipient]).await?;
    let participant = |id: &str| {
        users
            .iter()
            .find(|p| text(p, "userId") == id)
            .ok_or(StatusCode::NOT_FOUND)
    };
    let from = participant(payer)?;
    let to = participant(recipient)?;
    if from.get_str("workspaceGroupId").ok() != to.get_str("workspaceGroupId").ok() {
        return Err(StatusCode::NOT_FOUND.into());
    }
    let id = format!("cash:{recipient}:{}", req.request_id);
    let note = note.trim();
    let _guard = card_lock(&id).lock().await;
    let payment = match db
        .collection::<Document>("payments")
        .find_one(doc! {"_id":&id})
        .await?
    {
        Some(row) => row,
        None => {
            let mut row = doc! {"_id":&id,"checkoutSessionId":&id,"sourceId":&id,"userId":payer,"recipientUserId":recipient,"receiptPayerName":from.get("name").cloned(),"receiptRecipientName":to.get("name").cloned(),"receiptNote":note,
            "provider":method,"status":"approved","amount":req.amount,"currency":&req.currency,"auditKind":"payment","fulfillmentKind":"cash-receipt","bookingStatus":"received","createdDate":iso(OffsetDateTime::now_utc())};
            match save_payment(db, from, &mut row, false).await {
                Ok(()) => row,
                Err(PaymentError::Status(StatusCode::CONFLICT)) => payment_record(db, &id).await?,
                Err(e) => return Err(e),
            }
        }
    };
    if text(&payment, "userId") != payer
        || text(&payment, "recipientUserId") != recipient
        || text(&payment, "currency") != req.currency
        || payment_amount(&payment, "amount") != req.amount
        || payment.get_str("receiptNote").ok() != Some(note)
        || text(&payment, "provider") != method
        || text(&payment, "status") == "deleted"
    {
        return Err(StatusCode::CONFLICT.into());
    }
    let kind = if method == "bank-transfer" {
        "payment-transfer-received"
    } else {
        "payment-cash-received"
    };
    let mut payload = std::collections::BTreeMap::from([
        ("paymentId".into(), id.clone()),
        (
            "notification_title_key".into(),
            format!("notification.kind.{kind}.title"),
        ),
        (
            "notification_message_key".into(),
            format!("notification.kind.{kind}.message"),
        ),
    ]);
    if let Ok(group) = to.get_str("workspaceGroupId") {
        payload.insert("workspaceGroupId".into(), group.to_owned());
    }
    let tag = format!("{kind}:{id}");
    outbox
        .enqueue_once(
            &tag,
            &NotificationIntent {
                r#type: kind.into(),
                entity_type: "payment".into(),
                entity_id: id,
                recipient_scope: "payment-participant".into(),
                recipient_user_ids: vec![payer.into()],
                title: "Receipt recorded".into(),
                body: format!("{} recorded a payment receipt.", text(to, "name")),
                click_url: "/game?payments=1".into(),
                icon_url: "/assets/logo/heart.webp".into(),
                badge_url: "/assets/logo/heart.webp".into(),
                tag: tag.clone(),
                payload,
                created_user: recipient.into(),
            },
        )
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    history_mutation(db, recipient, payment).await
}

pub async fn delete_cash_receipt(
    db: &Database,
    recipient: &str,
    id: &str,
) -> Result<Value, PaymentError> {
    let _guard = card_lock(id).lock().await;
    let mut payment = payment_record(db, id).await?;
    if text(&payment, "fulfillmentKind") != "cash-receipt"
        || text(&payment, "recipientUserId") != recipient
    {
        return Err(StatusCode::NOT_FOUND.into());
    }
    let id = payment_id(&payment);
    let currency = text(&payment, "currency").to_uppercase();
    if currency.len() != 3 || !currency.bytes().all(|b| b.is_ascii_uppercase()) {
        return Err(StatusCode::CONFLICT.into());
    }
    payment.insert("status", "deleted");
    payment.insert("accountedSpentAmount", 0.);
    db.collection::<Document>("payments").update_one(doc!{"_id":payment.get("_id").cloned(),"recipientUserId":recipient,"fulfillmentKind":"cash-receipt"},doc!{"$set":{"status":"deleted","accountedSpentAmount":0.0}}).await?;
    // Keep the reversal marker and decrement atomic for each participant.
    let delta = -payment_amount(&payment, "amount");
    for (field, user) in [
        ("paymentSpentTotals", text(&payment, "userId")),
        ("paymentIncomeTotals", recipient),
    ] {
        db.collection::<Document>("users").update_one(doc!{"userId":user,"cashReceiptReversals":{"$ne":&id}},doc!{"$inc":{format!("{field}.{currency}"):delta,format!("paymentAllTotals.{currency}"):delta},"$addToSet":{"cashReceiptReversals":&id}}).await?;
    }
    history_mutation(db, recipient, payment).await
}
