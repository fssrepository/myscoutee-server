use crate::domain::events::dto::events_dtos::{CheckoutBasket, CheckoutStateChange};
use crate::domain::payments::service::event_checkout_basket::{load_basket, update_basket_state};
use crate::domain::{
    events::dto::events_dtos::CheckoutRequest,
    payments::service::event_checkout_basket::save_basket,
};
use axum::{
    Json, Router,
    extract::Query,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use myscoutee_base::domain::accounts::{AccountLogin, auth::Authenticated};
use serde::Deserialize;
use std::sync::Arc;

pub fn routes(login: Arc<AccountLogin>, labels: [Cache; 2]) -> Router {
    Router::new()
        .route(
            "/activities/events/checkout/payment-audit",
            get(payment_audit),
        )
        .route("/activities/events/checkout/authorize", post(authorize))
        .route("/activities/events/pay", post(pay))
        .route("/activities/events/checkout", post(checkout))
        .route(
            "/activities/events/checkout/promo-code/validate",
            post(promo).layer(Extension(labels)),
        )
        .route("/activities/events/checkout/basket", get(basket).post(save))
        .route("/activities/events/checkout/state", post(update_state))
        .with_state(login)
}

#[derive(Deserialize)]
struct BasketQuery {
    #[serde(rename = "userId")]
    _user_id: String,
    #[serde(rename = "sourceId")]
    source_id: String,
}

async fn basket(a: Authenticated, Query(q): Query<BasketQuery>) -> Result<Response, StatusCode> {
    let uid = a
        .principal
        .user
        .as_ref()
        .and_then(|u| u.get_str("userId").ok())
        .filter(|v| !v.is_empty())
        .ok_or(StatusCode::UNAUTHORIZED)?;
    Ok(basket_response(
        load_basket(&a.db, uid, &q.source_id)
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?,
    ))
}
fn basket_response(basket: Option<CheckoutBasket>) -> Response {
    match basket {
        Some(b) => Json(b).into_response(),
        None => StatusCode::OK.into_response(),
    }
}

async fn update_state(
    a: Authenticated,
    body: Result<Json<CheckoutStateChange>, axum::extract::rejection::JsonRejection>,
) -> Result<Response, StatusCode> {
    let req = body.map_err(|_| StatusCode::BAD_REQUEST)?.0;
    let user = a
        .principal
        .user
        .as_ref()
        .filter(|u| u.get_str("userId").is_ok_and(|id| !id.is_empty()))
        .ok_or(StatusCode::UNAUTHORIZED)?;
    Ok(basket_response(
        update_basket_state(&a.db, user, &req)
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?,
    ))
}

async fn save(
    a: Authenticated,
    body: Result<Json<CheckoutRequest>, axum::extract::rejection::JsonRejection>,
) -> Result<Response, StatusCode> {
    let req = body.map_err(|_| StatusCode::BAD_REQUEST)?.0;
    let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    Ok(basket_response(save_basket(&a.db, user, &req).await?))
}

use crate::domain::payments::service::event_checkout_pricing::{
    INVALID_PROMO_KEY, PromoValidation, validate_promo,
};
use axum::{Extension, http::HeaderMap};
use myscoutee_base::{common::bootstrap::header, domain::localization::Cache};
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PromoRequest {
    source_id: Option<String>,
    code: Option<String>,
}
async fn promo(
    a: Authenticated,
    headers: HeaderMap,
    Extension(labels): Extension<[Cache; 2]>,
    body: Result<Json<PromoRequest>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<PromoValidation>, StatusCode> {
    let q = body.map_err(|_| StatusCode::BAD_REQUEST)?.0;
    let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    let mut result = validate_promo(
        &a.db,
        user,
        q.source_id.as_deref().unwrap_or_default(),
        q.code.as_deref().unwrap_or_default(),
    )
    .await?;
    if !result.valid {
        let labels = labels[usize::from(a.demo)]
            .messages(header(&headers, "accept-language"))
            .await
            .snapshot();
        let lang = labels
            .bundle("", header(&headers, "accept-language"), "")
            .lang;
        result.message = Some(
            labels
                .message(lang, INVALID_PROMO_KEY)
                .unwrap_or("This promo code is not valid for this event.")
                .to_owned(),
        );
    }
    Ok(Json(result))
}

use crate::domain::payments::service::payment::{self, PaymentError};
#[derive(Deserialize)]
struct ProviderQuery {
    provider: Option<String>,
}
impl IntoResponse for PaymentError {
    fn into_response(self) -> Response {
        match self {
            PaymentError::Status(status) => status.into_response(),
            PaymentError::ProviderChanged(status, provider) => {
                let message = match provider.as_deref() {
                    Some("stripe") => "Payment provider changed to Stripe. Reconnect your card.",
                    Some("barion") => "Payment provider changed to Barion. Reconnect your card.",
                    _ => "Payment provider changed to Cash only. Start payment again.",
                };
                (status,Json(serde_json::json!({"code":"PAYMENT_PROVIDER_CHANGED","message":message,"currentProvider":provider}))).into_response()
            }
        }
    }
}
async fn checkout(
    a: Authenticated,
    Query(q): Query<ProviderQuery>,
    body: Result<Json<CheckoutRequest>, axum::extract::rejection::JsonRejection>,
) -> Result<Response, PaymentError> {
    let req = body.map_err(|_| StatusCode::BAD_REQUEST)?.0;
    let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    let result = payment::checkout(
        &a.db,
        user,
        a.demo,
        req,
        q.provider.as_deref().unwrap_or_default(),
    )
    .await?;
    Ok(Json(result).into_response())
}

#[derive(Deserialize)]
struct AuditQuery {
    #[serde(rename = "userId")]
    _user_id: String,
    #[serde(rename = "sourceId")]
    source_id: String,
    #[serde(rename = "paymentSessionId")]
    payment_session_id: String,
}
async fn payment_audit(
    a: Authenticated,
    Query(q): Query<AuditQuery>,
) -> Result<Response, StatusCode> {
    let uid = a
        .principal
        .user
        .as_ref()
        .and_then(|u| u.get_str("userId").ok())
        .ok_or(StatusCode::UNAUTHORIZED)?;
    match payment::payment_audit(&a.db, uid, &q.source_id, &q.payment_session_id)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
    {
        Some(value) => Ok(Json(value).into_response()),
        None => Ok(StatusCode::OK.into_response()),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PayQuery {
    payment_session_id: String,
    provider: Option<String>,
}
async fn pay(
    a: Authenticated,
    Query(q): Query<PayQuery>,
    body: Result<Json<CheckoutRequest>, axum::extract::rejection::JsonRejection>,
) -> Result<Response, PaymentError> {
    let req = body.map_err(|_| StatusCode::BAD_REQUEST)?.0;
    let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    Ok(Json(
        payment::pay(
            &a.db,
            user,
            a.demo,
            req,
            &q.payment_session_id,
            q.provider.as_deref().unwrap_or_default(),
        )
        .await?,
    )
    .into_response())
}

async fn authorize(
    a: Authenticated,
    Query(q): Query<ProviderQuery>,
    body: Result<Json<CheckoutRequest>, axum::extract::rejection::JsonRejection>,
) -> Result<Response, PaymentError> {
    let req = body.map_err(|_| StatusCode::BAD_REQUEST)?.0;
    let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    Ok(Json(
        payment::authorize_checkout(
            &a.db,
            user,
            a.demo,
            req,
            q.provider.as_deref().unwrap_or_default(),
            "",
            "client",
        )
        .await?,
    )
    .into_response())
}
