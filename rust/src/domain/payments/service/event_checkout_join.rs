use super::{
    event_checkout_basket::{finalize_basket_reservation, save_basket, text, update_basket_state},
    event_checkout_pricing::reprice_checkout,
    payment::{
        PaymentError, audit_entries, payment_amount, payment_by_session, payment_id, save_payment,
    },
    payment_gateway_webhook::finish_webhook,
    payment_simulator_registration_client::demo_provider,
    saved_payment_methods::provider_id,
};
use crate::domain::events::{
    dto::events_dtos::{
        CheckoutAssetSelection, CheckoutBasketItem, CheckoutRequest, CheckoutStateChange,
    },
    service::event_join::{JoinOutcome, JoinPlan, prepare_join},
};
use axum::http::StatusCode;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
};
use myscoutee_base::{
    common::{distinct_ids, first_non_blank, iso},
    domain::{
        accounts::profile_strings,
        notifications::{NotificationDelivery, NotificationIntent},
    },
};
use serde::Deserialize;
use time::OffsetDateTime;
const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct EventActionRequest {
    #[serde(flatten)]
    pub checkout: CheckoutRequest,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub booking_confirmed: bool,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub payment_session_id: String,
}

async fn require_cash_only(db: &Database, demo: bool) -> Result<(), PaymentError> {
    let active = if demo {
        demo_provider().await?
    } else {
        Some(provider_id(db).await?.ok_or(STORAGE)?)
    };
    if matches!(active.as_deref(), Some("stripe" | "barion")) {
        return Err(PaymentError::ProviderChanged(StatusCode::CONFLICT, active));
    }
    Ok(())
}

pub async fn join_checkout(
    db: &Database,
    demo: bool,
    user: &Document,
    outbox: &impl NotificationDelivery,
    req: EventActionRequest,
) -> Result<JoinOutcome, PaymentError> {
    let uid = text(user, "userId");
    let mut checkout = req.checkout;
    let source = checkout.source_id.trim().to_owned();
    let slot = checkout.slot_source_id.trim().to_owned();
    let session = req.payment_session_id.trim();
    let state = checkout.checkout_state.trim().to_owned();
    if req.booking_confirmed
        && checkout.total_amount > 0.
        && state.eq_ignore_ascii_case("confirmed")
        && session.is_empty()
    {
        require_cash_only(db, demo).await?
    }
    if uid.is_empty() || source.is_empty() {
        return Err(StatusCode::BAD_REQUEST.into());
    }
    checkout.user_id = uid.to_owned();
    checkout.source_id = source.clone();
    checkout.slot_source_id = slot.clone();
    checkout.checkout_state = state.clone();
    checkout.pending_reason = match state.as_str() {
        "waiting" => "waitlist",
        "approval-pending" => "approval",
        "" => checkout.pending_reason.trim(),
        _ => "",
    }
    .to_owned();
    let plan = prepare_join(db, user, &source, &slot, session, &checkout.pending_reason).await?;
    if let Some(result) = plan.initial_result {
        return Ok(JoinOutcome {
            result,
            ..Default::default()
        });
    }
    let mut payment = event_payment(db, session, uid, &source).await?;
    let update = plan.pending
        && !checkout.basket_items.is_empty()
        && matches!(state.as_str(), "waiting" | "approval-pending");
    if !state.is_empty() {
        if checkout.basket_items.iter().any(Option::is_some) {
            let priced = reprice_checkout(db, user, checkout).await?;
            save_basket(db, user, &priced).await?;
        } else {
            update_basket_state(
                db,
                user,
                &CheckoutStateChange {
                    source_id: Some(source.clone()),
                    checkout_state: Some(state),
                    checkout_session_id: Some(session.into()),
                    ..Default::default()
                },
            )
            .await?;
        }
    }
    let joined = plan
        .apply(db, user, outbox, req.booking_confirmed, session)
        .await
        .map_err(|_| STORAGE)?;
    if let Some(event) = &joined.booking {
        finalize_basket_reservation(db, uid, &source, false, payment.is_some()).await?;
        if let Some(row) = &mut payment {
            let policy = plan
                .event
                .get_document("pricing")
                .ok()
                .and_then(|p| p.get("cancellationPolicy"))
                .cloned();
            record_booking(
                db,
                user,
                row,
                event,
                joined.result["slotSourceId"].as_str(),
                policy,
            )
            .await
            .map_err(|_| STORAGE)?;
        }
    } else if update {
        notify_basket_update(outbox, &plan, user).await?;
    }
    Ok(joined)
}

pub(super) async fn record_booking(
    db: &Database,
    user: &Document,
    payment: &mut Document,
    event: &Document,
    slot: Option<&str>,
    policy: Option<Bson>,
) -> Result<(), PaymentError> {
    payment.insert("slotSourceId", slot);
    for (key, source) in [
        ("bookingStartAtIso", "startAtIso"),
        ("bookingEndAtIso", "endAtIso"),
    ] {
        let v = text(event, source);
        if !v.is_empty() {
            payment.insert(key, v);
        }
    }
    payment.insert("cancellationPolicy", policy);
    if text(payment, "bookingStatus") != "joined" || text(payment, "joinedAtIso").is_empty() {
        payment.insert("joinedAtIso", iso(OffsetDateTime::now_utc()));
    }
    payment.insert("bookingStatus", "joined");
    if text(payment, "refundStatus").is_empty() {
        payment.insert("refundStatus", "none");
    }
    save_payment(db, user, payment, true).await
}

async fn notify_basket_update(
    outbox: &impl NotificationDelivery,
    plan: &JoinPlan,
    user: &Document,
) -> Result<(), StatusCode> {
    let event = &plan.event;
    let uid = text(user, "userId");
    let source = text(event, "sourceId");
    let admins = profile_strings(&plan.before, "admins");
    let recipients = distinct_ids(
        std::iter::once(text(event, "creatorUserId"))
            .chain(admins.iter().map(String::as_str))
            .filter(|u| *u != uid),
    );
    if recipients.is_empty() {
        return Ok(());
    }
    let title = first_non_blank([text(event, "title")]).unwrap_or("event");
    let name = first_non_blank([text(user, "name"), uid]).unwrap_or("A member");
    let reason = match plan.kind {
        "waitlist" | "approval" => plan.kind,
        _ => "",
    };
    let (heading, body) = if reason == "waitlist" {
        (
            "Waitlist basket updated",
            format!(
                "{name} updated the waiting-list basket for {title}. Review the new selection."
            ),
        )
    } else {
        (
            "Booking update needs re-approval",
            format!(
                "{name} updated the checkout basket for {title}. Please re-approve the request."
            ),
        )
    };
    let kind = "event-checkout-basket-updated";
    let payload = std::collections::BTreeMap::from([
        ("eventId".into(), source.to_owned()),
        ("eventTitle".into(), text(event, "title").into()),
        ("memberUserId".into(), uid.into()),
        ("memberName".into(), name.into()),
        ("pendingReason".into(), reason.into()),
        ("checkoutAction".into(), "basket-update".into()),
        ("updatedAt".into(), iso(OffsetDateTime::now_utc())),
    ]);
    outbox
        .enqueue(&NotificationIntent {
            r#type: kind.into(),
            entity_type: "event".into(),
            entity_id: source.into(),
            recipient_scope: "event-admins".into(),
            recipient_user_ids: recipients,
            title: heading.into(),
            body,
            click_url: "/game".into(),
            icon_url: first_non_blank([text(event, "imageUrl")])
                .unwrap_or("/assets/logo/heart.webp")
                .into(),
            badge_url: "/assets/logo/heart.webp".into(),
            tag: format!("{kind}-{source}-{uid}"),
            payload,
            created_user: uid.into(),
        })
        .await
        .map_err(|_| STORAGE)?;
    Ok(())
}

// Reconstruct the join from stored values, never from webhook-supplied profile or basket data.
pub async fn fulfill_webhook(
    db: &Database,
    demo: bool,
    outbox: &impl NotificationDelivery,
    payment: &Document,
) -> Result<Option<(Document, JoinOutcome)>, PaymentError> {
    let uid = text(payment, "userId");
    let session = text(payment, "checkoutSessionId");
    let id = payment_id(payment);
    let profile = db
        .collection::<Document>("users")
        .find_one(doc! {"userId":uid,"deletedAtIso":{"$in":[null,""]}})
        .await?;
    let Some(user) = profile.filter(|_| !session.is_empty()) else {
        finish_webhook(db, demo, &id, false).await?;
        return Ok(None);
    };
    let source = text(payment, "sourceId");
    let items: Vec<CheckoutBasketItem> = audit_entries(payment, "basketItems")?;
    let mut selections: Vec<CheckoutAssetSelection> = Vec::new();
    for item in &items {
        if !item.sub_event_id.is_empty()
            && !item.resource_type.is_empty()
            && !selections.iter().any(|a| {
                a.sub_event_id == item.sub_event_id && a.resource_type == item.resource_type
            })
        {
            selections.push(CheckoutAssetSelection {
                sub_event_id: item.sub_event_id.clone(),
                resource_type: item.resource_type.clone(),
            })
        }
    }
    let req = EventActionRequest {
        booking_confirmed: true,
        payment_session_id: session.into(),
        checkout: CheckoutRequest {
            user_id: uid.into(),
            source_id: source.into(),
            slot_source_id: text(payment, "slotSourceId").into(),
            optional_sub_event_ids: profile_strings(payment, "optionalSubEventIds"),
            accepted_policy_ids: profile_strings(payment, "acceptedPolicyIds"),
            applied_promo_codes: profile_strings(payment, "appliedPromoCodes")
                .into_iter()
                .map(Some)
                .collect(),
            checkout_state: "pay".into(),
            total_amount: payment_amount(payment, "amount"),
            currency: text(payment, "currency").into(),
            basket_items: items.into_iter().map(Some).collect(),
            asset_selections: selections,
            pricing_summary_rows: audit_entries(payment, "pricingSummaryRows")?,
            line_items: audit_entries(payment, "lineItems")?,
            ..Default::default()
        },
    };
    let joined = match join_checkout(db, demo, &user, outbox, req).await {
        Ok(joined) => joined,
        Err(PaymentError::Status(s))
            if s.is_client_error() && text(payment, "bookingStatus") != "joined" =>
        {
            finish_webhook(db, demo, &id, false).await?;
            return Ok(None);
        }
        Err(_) => return Err(STORAGE.into()),
    };
    let accepted = joined.result["membershipStatus"] == "accepted";
    if accepted {
        update_basket_state(
            db,
            &user,
            &CheckoutStateChange {
                source_id: Some(source.into()),
                checkout_state: Some("pay".into()),
                result_state: Some("succeeded".into()),
                checkout_session_id: Some(session.into()),
            },
        )
        .await?;
    }
    finish_webhook(db, demo, &id, accepted).await?;
    Ok(Some((user, joined)))
}

pub async fn event_payment(
    db: &Database,
    session: &str,
    uid: &str,
    source: &str,
) -> Result<Option<Document>, PaymentError> {
    let payment = payment_by_session(db, session).await?;
    if payment
        .as_ref()
        .is_some_and(|p| text(p, "userId") != uid || text(p, "sourceId") != source)
    {
        return Err(StatusCode::FORBIDDEN.into());
    }
    Ok(payment)
}

pub async fn record_synced_booking(
    db: &Database,
    user: &Document,
    payment: Option<Document>,
    q: &crate::domain::events::dto::events_dtos::EventSyncRequest,
) -> Result<(), PaymentError> {
    let Some(mut payment) = payment else {
        return Ok(());
    };
    let slot = q.next_slot.as_ref();
    let slot_id = slot
        .and_then(|s| s.id.as_deref())
        .map(str::trim)
        .filter(|v| !v.is_empty());
    let times = doc! {"startAtIso":first_non_blank([slot.and_then(|s|s.start_at_iso.as_deref()).unwrap_or_default(),q.start_at_iso.as_deref().unwrap_or_default()]),
    "endAtIso":first_non_blank([slot.and_then(|s|s.end_at_iso.as_deref()).unwrap_or_default(),q.end_at_iso.as_deref().unwrap_or_default()])};
    let policy = q
        .pricing
        .as_ref()
        .and_then(|p| p.cancellation_policy.as_ref())
        .map(mongodb::bson::to_bson)
        .transpose()
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    record_booking(db, user, &mut payment, &times, slot_id, policy).await
}
