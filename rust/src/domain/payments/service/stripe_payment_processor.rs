use super::{
    deployment_payment_credential_resolver::Gateway,
    payment_gateway::{AuthorizationResult, RefundResult, execute},
};
use crate::domain::{
    events::dto::events_dtos::CheckoutRequest, payments::api::currency::currency_digits,
};
use axum::http::StatusCode;
use reqwest::Method;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::Value;
use std::collections::BTreeMap;

// Match the API contract pinned by stripe-java 24.0.0.
const STRIPE_VERSION: &str = "2023-10-16";

#[derive(Deserialize)]
pub(super) struct StripeIntent {
    id: String,
    status: String,
    currency: String,
    amount: i64,
    cancellation_reason: Option<String>,
    last_payment_error: Option<Value>,
    next_action: Option<Value>,
}
#[derive(Deserialize)]
struct Session {
    id: String,
    url: String,
    status: String,
    payment_intent: Option<String>,
}
#[derive(Deserialize)]
struct Refund {
    id: String,
    status: String,
    amount: i64,
    currency: String,
    payment_intent: String,
}

fn digits(currency: &str) -> Result<usize, StatusCode> {
    currency_digits(&currency.trim().to_ascii_uppercase())
        .map(|d| d.max(0) as usize)
        .ok_or(StatusCode::BAD_REQUEST)
}
fn minor(amount: f64, currency: &str) -> Result<String, StatusCode> {
    let d = digits(currency)?;
    if !amount.is_finite() {
        return Err(StatusCode::BAD_REQUEST);
    }
    // Move the decimal point on the shortest decimal representation before HALF_UP rounding.
    let raw = amount.abs().to_string();
    let (whole, frac) = raw.split_once('.').unwrap_or((&raw, ""));
    let mut units = format!("{whole}{frac:0<d$}");
    let end = whole.len() + d;
    let up = units.as_bytes().get(end).is_some_and(|c| *c >= b'5');
    units.truncate(end);
    let n = units
        .parse::<i128>()
        .ok()
        .and_then(|v| v.checked_add(i128::from(up)))
        .ok_or(StatusCode::BAD_REQUEST)?;
    i64::try_from(if amount < 0.0 { -n } else { n })
        .map(|v| v.to_string())
        .map_err(|_| StatusCode::BAD_REQUEST)
}
fn major(amount: i64, currency: &str) -> Result<f64, StatusCode> {
    Ok(amount as f64 / 10_f64.powi(digits(currency).map_err(|_| StatusCode::BAD_GATEWAY)? as i32))
}
impl StripeIntent {
    pub(super) fn authorization(self, checkout: &str) -> Result<AuthorizationResult, StatusCode> {
        if self.id.is_empty() {
            return Err(StatusCode::BAD_GATEWAY);
        }
        let status = match self.status.trim().to_ascii_lowercase().as_str() {
            "requires_action" => "customer_action_required",
            "requires_capture" => "authorized",
            "succeeded" => "captured",
            "canceled"
                if self
                    .cancellation_reason
                    .as_deref()
                    .is_some_and(|v| v.trim().eq_ignore_ascii_case("abandoned")) =>
            {
                "expired"
            }
            "canceled" => "released",
            "requires_payment_method" if self.last_payment_error.is_some() => "failed",
            _ => "authorization_pending",
        };
        let action_url = self
            .next_action
            .as_ref()
            .and_then(|v| v.pointer("/redirect_to_url/url"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        Ok(AuthorizationResult {
            provider: "stripe",
            checkout_id: checkout.to_owned(),
            authorization_id: self.id,
            status,
            amount: major(self.amount, &self.currency)?,
            currency: self.currency,
            action_url,
            capture_before_iso: String::new(),
            provider_status: self.status,
        })
    }
}
fn resource(id: &str) -> Result<&str, StatusCode> {
    let id = id.trim();
    if id.is_empty()
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    Ok(id)
}

impl Gateway {
    async fn stripe<T: DeserializeOwned>(
        &self,
        path: &str,
        params: Option<&BTreeMap<String, String>>,
        key: &str,
    ) -> Result<T, StatusCode> {
        if self.provider != "stripe" {
            return Err(StatusCode::SERVICE_UNAVAILABLE);
        }
        let method = if params.is_some() {
            Method::POST
        } else {
            Method::GET
        };
        let mut req = self
            .request(method, &format!("v1/{path}"))?
            .bearer_auth(&self.credential)
            .header("Stripe-Version", STRIPE_VERSION);
        if let Some(fields) = params {
            if key.trim().is_empty() {
                return Err(StatusCode::BAD_REQUEST);
            }
            req = req.header("Idempotency-Key", key.trim()).form(fields);
        }
        execute(req).await
    }
    pub async fn stripe_prepare(
        &self,
        req: &CheckoutRequest,
        session: &str,
        reference: &str,
    ) -> Result<AuthorizationResult, StatusCode> {
        let session = session.trim();
        let reference = reference.trim();
        if session.is_empty() || self.public_url.is_empty() {
            return Err(StatusCode::BAD_REQUEST);
        }
        let mut fields = BTreeMap::new();
        for (key, value) in [
            ("checkout_session_id", session),
            ("source_id", &req.source_id),
            ("user_id", &req.user_id),
        ] {
            fields.insert(format!("metadata[{key}]"), value.to_owned());
            if reference.is_empty() {
                fields.insert(
                    format!("payment_intent_data[metadata][{key}]"),
                    value.to_owned(),
                );
            }
        }
        let success = format!("{}/game?payment=success&session_id=", self.public_url);
        if !reference.is_empty() {
            fields.insert("amount".into(), minor(req.total_amount, &req.currency)?);
            fields.insert("currency".into(), req.currency.to_ascii_lowercase());
            fields.insert("payment_method".into(), reference.into());
            fields.insert("payment_method_types[0]".into(), "card".into());
            fields.insert("confirm".into(), "true".into());
            fields.insert("return_url".into(), format!("{success}{session}"));
            let intent: StripeIntent = self
                .stripe(
                    "payment_intents",
                    Some(&fields),
                    &format!("myscoutee:authorization:{session}"),
                )
                .await?;
            let id = intent.id.clone();
            return intent.authorization(&id);
        }
        fields.insert("mode".into(), "payment".into());
        fields.insert(
            "success_url".into(),
            format!("{success}{{CHECKOUT_SESSION_ID}}"),
        );
        fields.insert(
            "cancel_url".into(),
            format!("{}/game?payment=cancel", self.public_url),
        );
        fields.insert("client_reference_id".into(), session.into());
        fields.insert(
            "payment_intent_data[setup_future_usage]".into(),
            "off_session".into(),
        );
        for (i, item) in req.line_items.iter().enumerate() {
            let key = format!("line_items[{i}]");
            fields.insert(format!("{key}[quantity]"), "1".into());
            fields.insert(
                format!("{key}[price_data][currency]"),
                item.currency.to_ascii_lowercase(),
            );
            fields.insert(
                format!("{key}[price_data][unit_amount]"),
                minor(item.amount, &item.currency)?,
            );
            fields.insert(
                format!("{key}[price_data][product_data][name]"),
                item.label.clone(),
            );
            if !item.detail.is_empty() {
                fields.insert(
                    format!("{key}[price_data][product_data][description]"),
                    item.detail.clone(),
                );
            }
        }
        let s: Session = self
            .stripe(
                "checkout/sessions",
                Some(&fields),
                &format!("myscoutee:checkout:{session}"),
            )
            .await?;
        if s.id.is_empty() || s.url.is_empty() {
            return Err(StatusCode::BAD_GATEWAY);
        }
        Ok(AuthorizationResult {
            provider: "stripe",
            checkout_id: s.id,
            authorization_id: s.payment_intent.unwrap_or_default(),
            status: "customer_action_required",
            amount: req.total_amount,
            currency: req.currency.clone(),
            action_url: s.url,
            capture_before_iso: String::new(),
            provider_status: s.status,
        })
    }
    pub async fn stripe_intent(
        &self,
        checkout: &str,
        id: &str,
        operation: &str,
        key: &str,
        amount: Option<f64>,
    ) -> Result<AuthorizationResult, StatusCode> {
        let id = resource(id)?;
        let path = format!("payment_intents/{id}");
        let intent: StripeIntent = self.stripe(&path, None, "").await?;
        if intent.id != id {
            return Err(StatusCode::BAD_GATEWAY);
        }
        let mut fields = BTreeMap::new();
        match operation {
            "" => return intent.authorization(checkout),
            "capture" => {
                if let Some(value) = amount {
                    fields.insert("amount_to_capture".into(), minor(value, &intent.currency)?);
                }
            }
            "cancel" => {
                fields.insert("cancellation_reason".into(), "requested_by_customer".into());
            }
            _ => return Err(StatusCode::BAD_REQUEST),
        }
        let updated: StripeIntent = self
            .stripe(&format!("{path}/{operation}"), Some(&fields), key)
            .await?;
        if updated.id != id {
            return Err(StatusCode::BAD_GATEWAY);
        }
        updated.authorization("")
    }
    pub async fn stripe_refund(
        &self,
        id: &str,
        refund_id: &str,
        amount: f64,
        currency: &str,
        key: &str,
    ) -> Result<RefundResult, StatusCode> {
        let result: Refund = if refund_id.is_empty() {
            if amount <= 0.0 {
                return Err(StatusCode::BAD_REQUEST);
            }
            let fields = BTreeMap::from([
                ("payment_intent".into(), resource(id)?.to_owned()),
                ("amount".into(), minor(amount, currency)?),
                ("reason".into(), "requested_by_customer".into()),
            ]);
            self.stripe("refunds", Some(&fields), key).await?
        } else {
            self.stripe(&format!("refunds/{}", resource(refund_id)?), None, "")
                .await?
        };
        if result.id.is_empty()
            || result.payment_intent.is_empty()
            || !refund_id.is_empty() && refund_id != result.id
            || !id.is_empty() && id != result.payment_intent
        {
            return Err(StatusCode::BAD_GATEWAY);
        }
        let provider_status = result.status.trim().to_ascii_lowercase();
        let status = match provider_status.as_str() {
            "succeeded" => "succeeded",
            "failed" | "canceled" => "failed",
            _ => "pending",
        };
        Ok(RefundResult {
            provider: "stripe",
            authorization_id: result.payment_intent,
            refund_id: result.id,
            status,
            amount: major(result.amount, &result.currency)?,
            currency: result.currency,
            provider_status,
        })
    }
}
