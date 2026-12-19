use super::{
    event_checkout_basket::text,
    payment::{
        PaymentError, currency, payment_amount, payment_by_session, payment_id, payment_profile,
        save_payment,
    },
    payment_refund::{approve_policy_refund, payment_record, save_refund_history},
};
use axum::http::StatusCode;
use mongodb::Database;
use myscoutee_base::common::iso;
use time::OffsetDateTime;

pub struct AssetPaymentReplacement {
    pub predecessor: String,
    pub successor: String,
}
impl AssetPaymentReplacement {
    pub async fn validate(
        db: &Database,
        prior: &str,
        next: &str,
        from: &str,
        to: &str,
        id: &str,
        event: &str,
        stage: &str,
    ) -> Result<Option<Self>, PaymentError> {
        if prior.is_empty() {
            if !next.is_empty() {
                return Err(StatusCode::CONFLICT.into());
            }
            return Ok(None);
        }
        if next.is_empty() || from.is_empty() || to.is_empty() || from == to || id.is_empty() {
            return Err(StatusCode::BAD_REQUEST.into());
        }
        let old = payment_by_session(db, prior)
            .await?
            .ok_or(StatusCode::NOT_FOUND)?;
        let current = payment_by_session(db, next)
            .await?
            .ok_or(StatusCode::NOT_FOUND)?;
        if text(&old, "userId") != from
            || text(&current, "userId") != to
            || text(&old, "sourceId") != id
            || text(&current, "sourceId") != id
        {
            return Err(StatusCode::CONFLICT.into());
        }
        for (k, expected) in [("contextEventId", event), ("contextSubEventId", stage)] {
            let value = text(&current, k);
            if !expected.is_empty() && !value.is_empty() && value != expected {
                return Err(StatusCode::CONFLICT.into());
            }
            let value = text(&old, k);
            if !expected.is_empty() && !value.is_empty() && value != expected {
                return Err(StatusCode::CONFLICT.into());
            }
        }
        if !matches!(
            text(&current, "status"),
            "authorized" | "captured" | "approved"
        ) || text(&current, "bookingStatus") == "cancelled"
            || text(&current, "refundStatus") == "full"
        {
            return Err(StatusCode::CONFLICT.into());
        }
        if currency(text(&old, "currency")) != currency(text(&current, "currency"))
            || payment_amount(&old, "amount") != payment_amount(&current, "amount")
        {
            return Err(StatusCode::CONFLICT.into());
        }
        let (predecessor, successor) = (payment_id(&old), payment_id(&current));
        for (linked, expected) in [
            (text(&old, "successorPaymentId"), &successor),
            (text(&current, "predecessorPaymentId"), &predecessor),
        ] {
            if !linked.is_empty() && linked != expected {
                return Err(StatusCode::CONFLICT.into());
            }
        }
        Ok(Some(Self {
            predecessor,
            successor,
        }))
    }
    pub async fn complete(
        &self,
        db: &Database,
        demo: bool,
        actor: &str,
        event: &str,
        stage: &str,
    ) -> Result<(), PaymentError> {
        let mut old = payment_record(db, &self.predecessor).await?;
        let mut next = payment_record(db, &self.successor).await?;
        let now = iso(OffsetDateTime::now_utc());
        let prev = text(&next, "predecessorPaymentId");
        let following = text(&old, "successorPaymentId");
        if text(&next, "userId") != actor
            || !prev.is_empty() && prev != self.predecessor
            || !following.is_empty() && following != self.successor
        {
            return Err(StatusCode::CONFLICT.into());
        }
        if prev.is_empty() {
            next.insert("predecessorPaymentId", &self.predecessor);
            next.insert("contextEventId", event);
            next.insert("contextSubEventId", stage);
            next.insert("bookingStatus", "joined");
            if text(&next, "joinedAtIso").is_empty() {
                next.insert("joinedAtIso", &now);
            }
            if text(&next, "refundStatus").is_empty() {
                next.insert("refundStatus", "none");
            }
            let profile = payment_profile(db, &next).await?;
            save_payment(db, &profile, &mut next, true).await?;
        }
        if following.is_empty() {
            old.insert("successorPaymentId", &self.successor);
            old.insert("refundRequestStatus", "approved");
            old.insert("refundReviewedAtIso", &now);
            old.insert("refundReviewedByUserId", actor);
            let profile = payment_profile(db, &old).await?;
            save_payment(db, &profile, &mut old, true).await?;
        }
        if text(&old, "refundStatus") == "full" {
            save_refund_history(db, &old).await?;
        } else {
            approve_policy_refund(db,demo,&self.predecessor,&now,payment_amount(&old,"amount"),text(&old,"currency"),"assignment-manager-takeover","The predecessor payment was refunded after the successor paid and took over the Asset assignment.").await?;
        }
        Ok(())
    }
}
