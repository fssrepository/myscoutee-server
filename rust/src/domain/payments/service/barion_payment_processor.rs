use super::{
    deployment_payment_credential_resolver::Gateway,
    payment_gateway::{AuthorizationResult, RefundResult, execute},
};
use crate::domain::events::dto::events_dtos::CheckoutRequest;
use axum::http::StatusCode;
use myscoutee_base::common::name_uuid;
use reqwest::Method;
use serde_json::{Value, json};
use uuid::{Uuid, Variant};

fn text<'a>(row: &'a Value, key: &str) -> &'a str {
    row[key].as_str().unwrap_or_default().trim()
}
fn rows<'a>(row: &'a Value, key: &str) -> &'a [Value] {
    row[key].as_array().map(Vec::as_slice).unwrap_or_default()
}
fn number(v: &Value) -> Option<f64> {
    v.as_f64()
        .or_else(|| v.as_str()?.parse().ok())
        .filter(|v| v.is_finite())
}
fn valid_id(id: &str) -> bool {
    id.len() == 36
        && Uuid::parse_str(id).is_ok_and(|v| {
            matches!(v.get_version_num(), 1..=5) && v.get_variant() == Variant::RFC4122
        })
}
fn authorization(id: &str, row: &Value) -> AuthorizationResult {
    let tx = rows(row, "Transactions");
    let provider_status = text(row, "Status");
    let status = match provider_status.to_ascii_lowercase().as_str() {
        "prepared" | "started" | "inprogress" => "customer_action_required",
        "authorized" => "authorized",
        "succeeded"
            if !tx.is_empty()
                && tx
                    .iter()
                    .all(|t| text(t, "Status").eq_ignore_ascii_case("reversed")) =>
        {
            "released"
        }
        "succeeded" => "captured",
        "expired" => "expired",
        "canceled" | "failed" => "failed",
        _ => "authorization_pending",
    };
    AuthorizationResult {
        provider: "barion",
        checkout_id: id.into(),
        authorization_id: id.into(),
        status,
        amount: number(&row["Total"]).unwrap_or_default(),
        currency: text(row, "Currency").into(),
        action_url: text(row, "GatewayUrl").into(),
        capture_before_iso: text(row, "DelayedCaptureUntil").into(),
        provider_status: provider_status.into(),
    }
}
// Use integer units for allocation across transactions, including four-decimal currencies.
fn units(amount: f64) -> Option<i64> {
    let n = (amount * 10000.).round();
    ((0.0..=(1_u64 << 53) as f64).contains(&n) && n / 10000. == amount).then_some(n as i64)
}
fn allocation(source: &[Value], total: f64, refund_key: &str) -> Result<Value, StatusCode> {
    let mut remaining = units(total).ok_or(StatusCode::BAD_REQUEST)?;
    let mut items = Vec::new();
    let refundable = |t: &&Value| {
        refund_key.is_empty()
            || matches!(
                text(t, "TransactionType").to_ascii_lowercase().as_str(),
                "cardpayment" | "shop" | "banktransferpayment"
            )
    };
    for (index, t) in source.iter().filter(refundable).enumerate() {
        if !refund_key.is_empty() && remaining == 0 {
            break;
        }
        let part = remaining.min(
            number(&t["Total"])
                .and_then(units)
                .ok_or(StatusCode::BAD_GATEWAY)?,
        );
        if part == 0 && !refund_key.is_empty() {
            continue;
        }
        let id = text(t, "TransactionId");
        if id.is_empty() {
            return Err(StatusCode::BAD_GATEWAY);
        }
        let amount = part as f64 / 10000.;
        items.push(if refund_key.is_empty(){json!({"TransactionId":id,"Total":amount})}else{
 json!({"TransactionId":id,"POSTransactionId":format!("myscoutee-refund-{refund_key}-{index}"),"AmountToRefund":amount,"Comment":"MyScoutee approved refund"})
 });
        remaining -= part;
    }
    if remaining != 0 || items.is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }
    Ok(Value::Array(items))
}
impl Gateway {
    async fn barion_post(
        &self,
        action: &str,
        mut payload: Value,
        key: &str,
    ) -> Result<Value, StatusCode> {
        if self.provider != "barion" {
            return Err(StatusCode::SERVICE_UNAVAILABLE);
        }
        payload["POSKey"] = json!(self.credential);
        let mut req = self
            .request(Method::POST, &format!("v2/Payment/{action}"))?
            .header("content-type", "application/json")
            .body(payload.to_string());
        if !key.is_empty() {
            req = req.header("Idempotency-Key", key)
        }
        let response: Value = execute(req).await?;
        if !rows(&response, "Errors").is_empty() {
            return Err(StatusCode::BAD_GATEWAY);
        }
        Ok(response)
    }
    pub async fn barion_prepare(
        &self,
        req: &CheckoutRequest,
        session: &str,
        reference: &str,
    ) -> Result<AuthorizationResult, StatusCode> {
        let session = session.trim();
        let reference = reference.trim();
        if session.is_empty() || self.public_url.is_empty() || self.merchant.is_empty() {
            return Err(StatusCode::BAD_REQUEST);
        }
        let items=req.line_items.iter().map(|line|{
 let description=if line.detail.trim().is_empty(){&line.label}else{&line.detail};
 json!({"Name":line.label,"Description":description,"Quantity":1,"Unit":"pcs","UnitPrice":line.amount,"ItemTotal":line.amount})
 }).collect::<Vec<_>>();
        let id = format!("myscoutee:{session}");
        let mut payload = json!({"PaymentType":"Immediate","GuestCheckOut":true,"FundingSources":["BankCard"],"PaymentRequestId":id,"Locale":"en-US","Currency":req.currency.to_ascii_uppercase(),
 "Transactions":[{"POSTransactionId":format!("{id}:0"),"Payee":self.merchant,"Total":req.total_amount,"Items":items}],
 "RedirectUrl":format!("{}/game?payment=success",self.public_url),"CallbackUrl":format!("{}/api/payment/webhooks/barion",self.public_url)});
        if !reference.is_empty() {
            payload["RecurrenceType"] = json!("OneClickPayment");
            payload["TraceId"] = json!(reference);
        }
        let row = self.barion_post("Start", payload, "").await?;
        let id = text(&row, "PaymentId");
        if !valid_id(id) {
            return Err(StatusCode::BAD_GATEWAY);
        }
        let action_url = text(&row, "GatewayUrl");
        let provider_status = text(&row, "Status");
        let status = match provider_status.to_ascii_lowercase().as_str() {
            "succeeded" => "captured",
            "authorized" => "authorized",
            "failed" | "canceled" => "failed",
            _ if action_url.is_empty() => return Err(StatusCode::BAD_GATEWAY),
            _ => "customer_action_required",
        };
        Ok(AuthorizationResult {
            provider: "barion",
            checkout_id: id.into(),
            authorization_id: id.into(),
            status,
            amount: req.total_amount,
            currency: req.currency.clone(),
            action_url: action_url.into(),
            capture_before_iso: String::new(),
            provider_status: provider_status.into(),
        })
    }
    async fn barion_state(&self, id: &str) -> Result<Value, StatusCode> {
        if self.provider != "barion" || !valid_id(id) {
            return Err(StatusCode::BAD_REQUEST);
        }
        let row: Value = execute(
            self.request(Method::GET, &format!("v4/payment/{id}/paymentstate"))?
                .header("x-pos-key", &self.credential),
        )
        .await?;
        let returned = text(&row, "PaymentId");
        if !rows(&row, "Errors").is_empty()
            || !returned.is_empty() && !returned.eq_ignore_ascii_case(id)
        {
            return Err(StatusCode::BAD_GATEWAY);
        }
        Ok(row)
    }
    pub async fn barion_authorization(
        &self,
        id: &str,
        operation: &str,
        key: &str,
        amount: Option<f64>,
    ) -> Result<AuthorizationResult, StatusCode> {
        let row = self.barion_state(id).await?;
        let current = authorization(id, &row);
        if operation.is_empty() {
            return Ok(current);
        }
        if key.trim().is_empty() {
            return Err(StatusCode::BAD_REQUEST);
        }
        if matches!(
            (operation, current.status),
            ("capture", "captured") | ("cancel", "released")
        ) {
            return Ok(current);
        }
        if current.status != "authorized" {
            return Err(StatusCode::CONFLICT);
        }
        let mut payload = json!({"PaymentId":id});
        let action = match operation {
            "capture" => {
                let total = amount.unwrap_or(current.amount);
                if total < 0. || total > current.amount {
                    return Err(StatusCode::BAD_REQUEST);
                }
                payload["Transactions"] = allocation(rows(&row, "Transactions"), total, "")?;
                "Capture"
            }
            "cancel" => "CancelAuthorization",
            _ => return Err(StatusCode::BAD_REQUEST),
        };
        let response = self.barion_post(action, payload, "").await?;
        if response["IsSuccessful"] != true {
            return Err(StatusCode::BAD_GATEWAY);
        }
        Ok(authorization(id, &self.barion_state(id).await?))
    }
    pub async fn barion_refund(
        &self,
        id: &str,
        amount: f64,
        currency: &str,
        key: &str,
    ) -> Result<RefundResult, StatusCode> {
        if amount <= 0. || key.trim().is_empty() {
            return Err(StatusCode::BAD_REQUEST);
        }
        let row = self.barion_state(id).await?;
        if !text(&row, "Status").eq_ignore_ascii_case("succeeded") {
            return Err(StatusCode::CONFLICT);
        }
        let guid = name_uuid(key.trim());
        let entries = allocation(rows(&row, "Transactions"), amount, &guid)?;
        let resp = self
            .barion_post(
                "Refund",
                json!({"PaymentId":id,"TransactionsToRefund":entries}),
                &guid,
            )
            .await?;
        let transactions = rows(&resp, "RefundedTransactions");
        let success = !transactions.is_empty()
            && transactions
                .iter()
                .all(|t| text(t, "Status").eq_ignore_ascii_case("succeeded"));
        let mut total = 0_i64;
        for tx in transactions {
            total += number(&tx["Total"])
                .and_then(units)
                .ok_or(StatusCode::BAD_GATEWAY)?;
            if total > (1 << 53) {
                return Err(StatusCode::BAD_GATEWAY);
            }
        }
        let currency = if currency.trim().is_empty() {
            text(&row, "Currency").into()
        } else {
            currency.trim().to_ascii_uppercase()
        };
        Ok(RefundResult {
            provider: "barion",
            authorization_id: id.into(),
            refund_id: guid,
            status: if success { "succeeded" } else { "failed" },
            amount: total as f64 / 10000.,
            currency,
            provider_status: if success {
                "Succeeded".into()
            } else {
                "Failed".into()
            },
        })
    }
}
