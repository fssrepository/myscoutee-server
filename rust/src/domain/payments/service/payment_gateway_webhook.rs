use super::{
    deployment_payment_credential_resolver::resolve_gateway,
    event_checkout_basket::text,
    payment::{
        PaymentError, apply_gateway_authorization, payment_amount, payment_id, persist_payment,
    },
    payment_gateway::AuthorizationResult,
    payment_refund::{approve_policy_refund, payment_record},
    stripe_payment_processor::StripeIntent,
};
use axum::http::StatusCode;
use mongodb::{Database, bson::Document};
use ring::hmac;
use serde_json::Value;
use subtle::ConstantTimeEq;
use time::OffsetDateTime;
type Webhook = Result<Option<Document>, PaymentError>;

fn stripe_signature_valid(body: &[u8], header: &str, demo: bool) -> bool {
    let key = if demo {
        "PAYMENT_SIMULATOR_WEBHOOK_SECRET"
    } else {
        "PAYMENT_STRIPE_WEBHOOK_SECRET"
    };
    let Ok(secret) = std::env::var(key) else {
        return false;
    };
    if secret.trim().is_empty() {
        return false;
    }
    let parts = header.split(',').filter_map(|s| s.trim().split_once('='));
    let Some(timestamp) = parts
        .clone()
        .find(|p| p.0 == "t")
        .and_then(|v| v.1.parse::<i64>().ok())
    else {
        return false;
    };
    if timestamp < OffsetDateTime::now_utc().unix_timestamp() - 300 {
        return false;
    }
    let mut ctx =
        hmac::Context::with_key(&hmac::Key::new(hmac::HMAC_SHA256, secret.trim().as_bytes()));
    ctx.update(format!("{timestamp}.").as_bytes());
    ctx.update(body);
    let expected: String = ctx
        .sign()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    parts
        .filter(|p| p.0 == "v1")
        .any(|(_, v)| bool::from(expected.as_bytes().ct_eq(v.as_bytes())))
}

pub async fn stripe_webhook(db: &Database, demo: bool, body: &[u8], signature: &str) -> Webhook {
    if !stripe_signature_valid(body, signature, demo) {
        return Err(StatusCode::UNAUTHORIZED.into());
    }
    let event: Value = serde_json::from_slice(body).map_err(|_| StatusCode::BAD_REQUEST)?;
    let object = &event["data"]["object"];
    // Use the object type and API version expected by the pinned Stripe SDK.
    if event["api_version"] != "2023-10-16" || object["object"] != "payment_intent" {
        return Ok(None);
    }
    let session = object["metadata"]["checkout_session_id"]
        .as_str()
        .unwrap_or_default();
    let intent: StripeIntent =
        serde_json::from_value(object.clone()).map_err(|_| StatusCode::BAD_REQUEST)?;
    let id = event["id"].as_str().unwrap_or_default();
    apply_webhook(
        db,
        demo,
        session,
        intent.authorization("")?,
        &format!("stripe:{id}"),
    )
    .await
}

pub async fn barion_webhook(db: &Database, demo: bool, id: &str) -> Webhook {
    let id = id.trim();
    if id.is_empty() {
        return Err(StatusCode::BAD_REQUEST.into());
    }
    let gateway = resolve_gateway(db, demo, "barion", false).await?;
    let result = gateway.barion_authorization(id, "", "", None).await?;
    let event_id = format!(
        "barion:{id}:{}:{}",
        result.status,
        result.provider_status.trim().to_ascii_lowercase()
    );
    apply_webhook(db, demo, "", result, &event_id).await
}

// Even a duplicate capture can have an unfinished booking or refund.
async fn apply_webhook(
    db: &Database,
    demo: bool,
    session: &str,
    result: AuthorizationResult,
    event_id: &str,
) -> Webhook {
    let payment = apply_gateway_authorization(db, None, session, &result, event_id)
        .await?
        .payment;
    if text(&payment, "status") != "captured" || text(&payment, "fulfillmentStatus") == "succeeded"
    {
        return Ok(None);
    }
    if text(&payment, "fulfillmentStatus") == "failed" {
        refund_failed_fulfillment(
            db,
            demo,
            &payment,
            "The captured payment could not be fulfilled.",
        )
        .await?;
        return Ok(None);
    }
    if text(&payment, "fulfillmentKind") == "client" {
        return Ok(None);
    }
    Ok(Some(payment))
}

async fn refund_failed_fulfillment(
    db: &Database,
    demo: bool,
    p: &Document,
    reason: &str,
) -> Result<(), PaymentError> {
    approve_policy_refund(
        db,
        demo,
        &payment_id(p),
        "",
        payment_amount(p, "amount"),
        text(p, "currency"),
        "fulfillment-compensation",
        reason,
    )
    .await?;
    Ok(())
}

// Only definitive membership outcomes can finish a payment. A transport
// error may follow a committed membership and must allow redelivery.
pub async fn finish_webhook(
    db: &Database,
    demo: bool,
    id: &str,
    accepted: bool,
) -> Result<(), PaymentError> {
    let mut p = payment_record(db, id).await?;
    if text(&p, "status") != "captured" || text(&p, "fulfillmentStatus") == "succeeded" {
        return Ok(());
    }
    if accepted {
        p.insert("fulfillmentStatus", "succeeded");
        p.remove("lastGatewayError");
        return persist_payment(db, &mut p, true).await;
    }
    let reason = "The event place could not be fulfilled after payment authorization.";
    p.insert("fulfillmentStatus", "failed");
    p.insert("lastGatewayError", reason);
    persist_payment(db, &mut p, true).await?;
    refund_failed_fulfillment(db, demo, &p, reason).await
}
