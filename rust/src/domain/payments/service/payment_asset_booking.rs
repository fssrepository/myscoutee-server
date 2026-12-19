use super::{
    event_checkout_basket::{stored_amount, text},
    event_checkout_join::{event_payment, record_booking},
    payment::{
        PaymentError, currency, latest_revision, payment_amount, payment_id, payment_profile,
        revision_root, save_payment,
    },
    payment_refund::cancel_booking,
};
use crate::domain::payments::api::service_slot_pricing::money;
use axum::http::StatusCode;
use mongodb::{
    Database,
    bson::{Bson, Document, doc, oid::ObjectId},
};
use myscoutee_base::{
    common::{first_non_blank, iso},
    domain::accounts::count,
};
use time::OffsetDateTime;
use uuid::Uuid;
type Result<T> = std::result::Result<T, PaymentError>;

struct AssetPaymentChange {
    payment: Document,
    booking: Document,
    policy: Option<Bson>,
    action: BookingAction,
}
enum BookingAction {
    Cancel,
    Join,
    Revise(Document),
}
#[derive(Default)]
pub struct AssetPayments(Vec<AssetPaymentChange>);

fn quantity(b: &Document) -> i64 {
    count(b, "quantity").max(1)
}

impl AssetPayments {
    // Validate every changed session before persisting the asset. A booking cannot
    // reassign a payment from a different payer or resource.
    pub async fn prepare(
        &mut self,
        db: &Database,
        id: &str,
        previous: Option<&Document>,
        next: Option<&Document>,
        old_policy: Option<&Bson>,
        policy: Option<&Bson>,
    ) -> Result<()> {
        let empty = Document::new();
        let old = previous
            .and_then(|r| r.get_document("booking").ok())
            .unwrap_or(&empty);
        let booking = next
            .and_then(|r| r.get_document("booking").ok())
            .unwrap_or(&empty);
        let (prev, session) = (
            text(old, "paymentSessionId"),
            text(booking, "paymentSessionId"),
        );
        if session.is_empty() && next.is_some() {
            return Ok(());
        }
        let old_user = text(previous.unwrap_or(&empty), "userId");
        let user = text(next.unwrap_or(&empty), "userId");
        if !prev.is_empty() && session != prev {
            let payment = event_payment(db, prev, old_user, id)
                .await?
                .ok_or(StatusCode::FORBIDDEN)?;
            self.0.push(AssetPaymentChange {
                payment,
                booking: old.clone(),
                policy: old_policy.cloned(),
                action: BookingAction::Cancel,
            });
        }
        if session.is_empty() {
            return Ok(());
        }
        if session == prev
            && quantity(old) == quantity(booking)
            && payment_amount(old, "totalAmount") == payment_amount(booking, "totalAmount")
            && old_user == user
        {
            return Ok(());
        }
        let payment = event_payment(db, session, user, id)
            .await?
            .ok_or(StatusCode::FORBIDDEN)?;
        let action = if session == prev {
            BookingAction::Revise(old.clone())
        } else {
            BookingAction::Join
        };
        self.0.push(AssetPaymentChange {
            payment,
            booking: booking.clone(),
            policy: policy.cloned(),
            action,
        });
        Ok(())
    }
    pub async fn apply(self, db: &Database, title: &str, demo: bool) -> Result<()> {
        for change in self.0 {
            let AssetPaymentChange {
                mut payment,
                booking: b,
                policy,
                action,
            } = change;
            if let BookingAction::Revise(previous) = action {
                revise(db, payment, title, &previous, &b).await?;
                continue;
            }
            let profile = payment_profile(db, &payment).await?;
            if matches!(action, BookingAction::Cancel) {
                cancel_booking(
                    db,
                    &profile,
                    payment,
                    text(&b, "startAtIso"),
                    policy.as_ref(),
                    demo,
                )
                .await?;
                continue;
            }
            payment.insert("contextEventId", first_non_blank([text(&b, "eventId")]));
            payment.insert(
                "contextSubEventId",
                first_non_blank([text(&b, "subEventId")]),
            );
            if text(&payment, "fulfillmentKind") == "client"
                && matches!(text(&payment, "status"), "authorized" | "captured")
                && text(&payment, "fulfillmentStatus") != "succeeded"
            {
                payment.insert("fulfillmentStatus", "succeeded");
                payment.insert("lastGatewayError", Bson::Null);
            }
            let slot = first_non_blank([text(&b, "slotKey"), text(&b, "subEventId")]);
            record_booking(db, &profile, &mut payment, &b, slot, policy).await?;
        }
        Ok(())
    }
}

async fn revise(
    db: &Database,
    anchor: Document,
    title: &str,
    before: &Document,
    b: &Document,
) -> Result<()> {
    let p = latest_revision(db, anchor).await?;
    let old = money(
        stored_amount(b, "previousTotalAmount")
            .or_else(|| stored_amount(before, "totalAmount"))
            .unwrap_or_else(|| payment_amount(&p, "amount"))
            .max(0.),
    );
    let total = payment_amount(b, "totalAmount");
    let previous = if stored_amount(before, "quantity").is_none() {
        count(&p, "bookingQuantity").max(1)
    } else {
        quantity(before)
    };
    let qty = quantity(b);
    if old == total && previous == qty {
        return Ok(());
    }
    let now = iso(OffsetDateTime::now_utc());
    let delta = money(total - old);
    let code = currency(text(b, "currency"));
    let mut row = doc! {"_id":ObjectId::new(),"provider":first_non_blank([text(&p,"provider"),"audit"]),"status":first_non_blank([text(&p,"status"),"approved"]),
    "amount":total,"currency":&code,"checkoutSessionId":format!("audit_revision_{}",Uuid::new_v4()),"basketItems":[],
    "pricingSummaryRows":[
    {"key":"base-payment-audit","label":"asset.borrow.payment.previous.total","amount":old,"currency":&code},
    {"key":"quantity-adjustment","label":"asset.borrow.payment.quantity.adjustment","detail":format!("{previous} → {qty}"),"amount":delta,"currency":&code}],
    "lineItems":[{"id":format!("resource:{}",text(&p,"sourceId")),"kind":"resource","label":first_non_blank([title,"Asset booking"]),"detail":text(b,"timeframe"),"amount":total,"currency":&code}],
    "bookingStatus":first_non_blank([text(&p,"bookingStatus"),"joined"]),"joinedAtIso":&now,"refundStatus":"none","auditKind":"booking_price_revision",
    "revisionRootSessionId":revision_root(&p),"supersedesPaymentId":payment_id(&p),"revisionNumber":count(&p,"revisionNumber")+1,"adjustmentAmount":delta,"bookingQuantity":qty,"createdDate":&now};
    for key in [
        "userId",
        "recipientUserId",
        "sourceId",
        "slotSourceId",
        "bookingStartAtIso",
        "optionalSubEventIds",
        "acceptedPolicyIds",
        "appliedPromoCodes",
        "cancellationPolicy",
    ] {
        row.insert(key, p.get(key));
    }
    save_payment(db, &Document::new(), &mut row, false).await
}
