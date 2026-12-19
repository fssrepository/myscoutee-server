use super::{
    event_checkout_basket::{load_basket, save_basket, text, update_basket_state},
    event_checkout_join::{EventActionRequest, join_checkout},
    payment::{PaymentError, authorize_checkout},
    payment_refund_calculator::payment_time,
};
use crate::domain::events::{
    dto::events_dtos::{CheckoutRequest, CheckoutStateChange},
    service::event_join::{
        JoinOutcome, join_event_record, join_has, join_result, join_snapshot, record_full,
    },
};
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
};
use myscoutee_base::{
    common::{distinct_ids, first_non_blank},
    domain::notifications::NotificationDelivery,
};
use serde::Deserialize;
use serde_json::json;
use std::collections::{HashMap, HashSet};

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct EventPaymentRequest {
    pub source_id: String,
    pub slot_source_id: Option<String>,
    pub checkout_session_id: Option<String>,
    pub checkout_request: Option<CheckoutRequest>,
}

pub(super) async fn latest_open_event_payment(
    db: &Database,
    uid: &str,
    source: &str,
) -> mongodb::error::Result<Option<Document>> {
    latest_event_payment(db, uid, source, false).await
}
pub(super) async fn latest_event_payment(
    db: &Database,
    uid: &str,
    source: &str,
    joined: bool,
) -> mongodb::error::Result<Option<Document>> {
    Ok(open_event_payments(db, uid, source.into(), joined, false)
        .await?
        .remove(source))
}
pub async fn pending_event_join_ids(
    db: &Database,
    uid: &str,
    ids: &[String],
) -> mongodb::error::Result<HashSet<String>> {
    if uid.is_empty() || ids.is_empty() {
        return Ok(HashSet::new());
    }
    let rows = open_event_payments(db, uid, doc! {"$in":ids}.into(), false, true).await?;
    Ok(rows
        .into_iter()
        .filter_map(|(id, row)| (text(&row, "bookingStatus") != "joined").then_some(id))
        .collect())
}

async fn open_event_payments(
    db: &Database,
    uid: &str,
    source: Bson,
    joined: bool,
    summary: bool,
) -> mongodb::error::Result<HashMap<String, Document>> {
    let mut filter = doc! {"userId":uid,"sourceId":source,"auditKind":{"$in":[null,"","payment"]},"bookingStatus":{"$ne":"cancelled"},"refundStatus":{"$ne":"full"}};
    if joined {
        filter.insert("bookingStatus", "joined");
    }
    let payments = db.collection::<Document>("payments");
    let mut query = payments.find(filter);
    if summary {
        query = query.projection(
            doc! {"_id":0,"sourceId":1,"bookingStatus":1,"joinedAtIso":1,"createdDate":1},
        );
    }
    let mut rows = query.await?;
    let mut best = HashMap::new();
    let date = |row: &Document| {
        first_non_blank([text(row, "joinedAtIso"), text(row, "createdDate")])
            .and_then(payment_time)
            .map_or(0, |t| t.unix_timestamp_nanos().div_euclid(1_000_000))
    };
    while let Some(row) = rows.try_next().await? {
        let id = text(&row, "sourceId");
        if best
            .get(id)
            .is_none_or(|current| date(&row) > date(current))
        {
            best.insert(id.to_owned(), row);
        }
    }
    Ok(best)
}

async fn update(
    db: &Database,
    user: &Document,
    source: &str,
    state: &str,
    result: &str,
    session: &str,
) -> Result<(), PaymentError> {
    update_basket_state(
        db,
        user,
        &CheckoutStateChange {
            source_id: Some(source.into()),
            checkout_state: Some(state.into()),
            result_state: Some(result.into()),
            checkout_session_id: Some(session.into()),
        },
    )
    .await?;
    Ok(())
}

pub async fn pay_event_checkout(
    db: &Database,
    demo: bool,
    user: &Document,
    outbox: &impl NotificationDelivery,
    req: EventPaymentRequest,
    provider: &str,
) -> Result<Option<JoinOutcome>, PaymentError> {
    let uid = text(user, "userId");
    let source = req.source_id.trim();
    if uid.is_empty() || source.is_empty() {
        return Err(StatusCode::BAD_REQUEST.into());
    }
    let requested_slot = req.slot_source_id.as_deref().unwrap_or_default().trim();
    let mut basket = None;
    let mut method = String::new();
    if let Some(mut q) = req.checkout_request {
        method = std::mem::take(&mut q.payment_method_id);
        if !q.basket_items.is_empty() {
            q.user_id = uid.into();
            q.source_id = source.into();
            q.slot_source_id = first_non_blank([&q.slot_source_id, requested_slot])
                .unwrap_or_default()
                .into();
            q.checkout_state = "confirmed".into();
            q.pending_reason.clear();
            basket = save_basket(db, user, &q).await?;
        }
    }
    if basket.is_none() {
        basket = load_basket(db, uid, source).await?;
    }
    let Some(basket) = basket.filter(|b| !b.items.is_empty()) else {
        return Ok(None);
    };
    let slot = first_non_blank([
        basket.slot_source_id.as_deref().unwrap_or_default(),
        requested_slot,
    ])
    .unwrap_or_default();
    let target = if slot.is_empty() { source } else { slot };
    let snapshot = join_snapshot(db, target).await?;
    let mut event = join_event_record(db, target, !slot.is_empty()).await?;
    if event.as_ref().is_some_and(|p| {
        p.get_str("workspaceGroupId").ok() != user.get_str("workspaceGroupId").ok()
            || !slot.is_empty() && text(p, "parentEventId") != source
    }) {
        return Err(StatusCode::FORBIDDEN.into());
    }
    if let Some(full) = event.as_ref().filter(|e| record_full(e)) {
        let prior = latest_open_event_payment(db, uid, target).await?;
        if !prior.is_some_and(|p| text(&p, "bookingStatus") == "joined") {
            update(db, user, source, "waiting", "", "").await?;
            return Ok(Some(JoinOutcome {
                result: join_result(
                    full, &snapshot, source, slot, "pending", "waitlist", "", false,
                ),
                ..Default::default()
            }));
        }
    }
    if event.is_none() {
        event = join_event_record(db, source, false).await?;
    }
    let record = event.unwrap_or_default();
    let optional = distinct_ids(basket.items.iter().map(|item| item.sub_event_id.as_str()));
    let codes: Vec<_> = basket.applied_promo_codes.into_iter().map(Some).collect();
    let pay = CheckoutRequest {
        user_id: uid.into(),
        source_id: source.into(),
        slot_source_id: slot.into(),
        checkout_state: "pay".into(),
        pricing_summary_rows: basket.pricing_summary_rows,
        line_items: basket.line_items,
        total_amount: basket.total_amount,
        currency: basket.currency,
        applied_promo_codes: codes.clone(),
        payment_method_id: method,
        basket_items: basket.items.into_iter().map(Some).collect(),
        optional_sub_event_ids: optional.clone(),
        ..Default::default()
    };
    let session = authorize_checkout(
        db,
        user,
        demo,
        pay,
        provider,
        req.checkout_session_id.as_deref().unwrap_or_default(),
        "event_join",
    )
    .await?;
    if session.mode == "gateway"
        && !matches!(
            session.status.as_str(),
            "authorized" | "captured" | "approved"
        )
    {
        update(db, user, source, "pay", "pending", &session.id).await?;
        let mut result = join_result(
            &record,
            &snapshot,
            source,
            slot,
            "payment_pending",
            "",
            &session.id,
            false,
        );
        result["reason"] = json!("payment_authorization_pending");
        result["paymentStatus"] = json!(session.status);
        result["paymentUrl"] = json!(session.payment_url);
        return Ok(Some(JoinOutcome {
            result,
            ..Default::default()
        }));
    }
    let joined = if join_has(&snapshot, "acceptedMemberUserIds", uid) {
        JoinOutcome {
            result: join_result(
                &record,
                &snapshot,
                source,
                slot,
                "accepted",
                "",
                &session.id,
                false,
            ),
            ..Default::default()
        }
    } else {
        let join = EventActionRequest {
            checkout: CheckoutRequest {
                user_id: uid.into(),
                source_id: source.into(),
                slot_source_id: slot.into(),
                optional_sub_event_ids: optional,
                applied_promo_codes: codes,
                ..Default::default()
            },
            booking_confirmed: true,
            payment_session_id: session.id.clone(),
        };
        match join_checkout(db, demo, user, outbox, join).await {
            Ok(out) => out,
            Err(e) => {
                if !matches!(&e,PaymentError::Status(s) if s.is_server_error()) {
                    update(db, user, source, "pay", "failed", &session.id).await?;
                }
                return Err(e);
            }
        }
    };
    let (state, result) = if joined.result["membershipStatus"] == "accepted" {
        ("pay", "succeeded")
    } else {
        let status = match joined.result["pendingReason"].as_str() {
            Some("approval") => "approval-pending",
            Some("waitlist") => "waiting",
            _ => "confirmed",
        };
        (status, "")
    };
    update(db, user, source, state, result, &session.id).await?;
    Ok(Some(joined))
}
