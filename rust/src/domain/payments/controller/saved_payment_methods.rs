use crate::domain::payments::service::{
    payment::PaymentError, payment_euro, payment_refund,
    payment_simulator_registration_client::callback_authorized, saved_payment_methods as methods,
};
use axum::{
    Json, Router,
    extract::{Path, Query, State, rejection::JsonRejection},
    http::{HeaderMap, StatusCode},
    routing::{delete, get, post},
};
use myscoutee_base::{
    common::bootstrap::header,
    domain::accounts::{AccountLogin, auth::Authenticated},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;

pub fn routes(login: Arc<AccountLogin>) -> Router {
    Router::new()
        .route("/payment-methods", get(cards))
        .route("/payment-methods/summary-currency", post(currency))
        .route("/payment-methods/{paymentMethodId}", delete(delete_card))
        .route("/payment-methods/registrations", post(begin))
        .route(
            "/payment-methods/registrations/{registrationId}",
            get(registration),
        )
        .route("/payment-methods/registrations/callback", post(callback))
        .route("/payment-methods/history", get(history))
        .route("/payment-methods/history/cash", post(record_receipt))
        .route(
            "/payment-methods/history/cash/{paymentId}",
            delete(delete_receipt),
        )
        .route(
            "/payment-methods/history/{paymentId}/refund-request",
            post(request_refund),
        )
        .route(
            "/payment-methods/history/{paymentId}/refund-approve",
            post(approve_refund),
        )
        .route(
            "/payment-methods/{paymentMethodId}/history",
            get(card_history),
        )
        .with_state(login)
}

fn owner(a: &Authenticated) -> Result<&str, StatusCode> {
    a.principal
        .user
        .as_ref()
        .and_then(|u| u.get_str("userId").ok())
        .filter(|u| !u.is_empty())
        .ok_or(StatusCode::UNAUTHORIZED)
}

#[derive(Deserialize)]
struct Page {
    page: Option<i32>,
    size: Option<i32>,
}
async fn cards(a: Authenticated, Query(q): Query<Page>) -> Result<Json<Value>, PaymentError> {
    Ok(Json(
        methods::saved_cards(
            &a.db,
            owner(&a)?,
            a.demo,
            q.page.unwrap_or(0),
            q.size.unwrap_or(6),
        )
        .await?,
    ))
}
#[derive(Deserialize, Serialize)]
struct Currency {
    currency: String,
}
async fn currency(
    a: Authenticated,
    body: Result<Json<Currency>, JsonRejection>,
) -> Result<Json<Currency>, PaymentError> {
    let req = body.map_err(|_| StatusCode::BAD_REQUEST)?;
    payment_euro::select_currency(
        &a.db,
        a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?,
        &req.currency,
    )
    .await?;
    Ok(req)
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Begin {
    provider: Option<String>,
    replaces_payment_method_id: Option<String>,
}
async fn begin(
    a: Authenticated,
    body: Result<Json<Begin>, JsonRejection>,
) -> Result<Json<Value>, PaymentError> {
    let req = body.map_err(|_| StatusCode::BAD_REQUEST)?;
    Ok(Json(
        methods::begin_registration(
            &a.db,
            owner(&a)?,
            a.demo,
            req.provider.as_deref().unwrap_or_default(),
            req.replaces_payment_method_id
                .as_deref()
                .unwrap_or_default(),
        )
        .await?,
    ))
}
async fn registration(
    a: Authenticated,
    Path(id): Path<String>,
) -> Result<Json<Value>, PaymentError> {
    Ok(Json(
        methods::card_registration(&a.db, owner(&a)?, &id, a.demo, None).await?,
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Callback {
    registration_id: String,
    status: Option<String>,
}
async fn callback(
    State(login): State<Arc<AccountLogin>>,
    headers: HeaderMap,
    body: Result<Json<Callback>, JsonRejection>,
) -> Result<(), PaymentError> {
    if !callback_authorized(header(&headers, "authorization")) {
        return Err(StatusCode::UNAUTHORIZED.into());
    }
    let req = body.map_err(|_| StatusCode::BAD_REQUEST)?;
    methods::card_registration(
        &login.databases.demo,
        "",
        &req.registration_id,
        true,
        Some(req.status.as_deref().unwrap_or_default()),
    )
    .await?;
    Ok(())
}
async fn delete_card(a: Authenticated, Path(id): Path<String>) -> Result<StatusCode, PaymentError> {
    methods::delete_card(&a.db, owner(&a)?, &id, a.demo).await?;
    Ok(StatusCode::NO_CONTENT)
}

use crate::domain::payments::service::payment_history::payment_history;
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HistoryQuery {
    page: Option<i32>,
    size: Option<i32>,
    direction: Option<String>,
    counterparty_user_id: Option<String>,
}
async fn history(
    a: Authenticated,
    Query(q): Query<HistoryQuery>,
) -> Result<Json<Value>, PaymentError> {
    Ok(Json(
        payment_history(
            &a.db,
            owner(&a)?,
            "",
            q.direction.as_deref().unwrap_or_default(),
            q.counterparty_user_id.as_deref().unwrap_or_default(),
            q.page.unwrap_or(0),
            q.size.unwrap_or(20),
        )
        .await?,
    ))
}
async fn card_history(
    a: Authenticated,
    Path(id): Path<String>,
    Query(q): Query<Page>,
) -> Result<Json<Value>, PaymentError> {
    Ok(Json(
        payment_history(
            &a.db,
            owner(&a)?,
            &id,
            "all",
            "",
            q.page.unwrap_or(0),
            q.size.unwrap_or(20),
        )
        .await?,
    ))
}

async fn request_refund(
    State(login): State<Arc<AccountLogin>>,
    a: Authenticated,
    Path(id): Path<String>,
) -> Result<Json<Value>, PaymentError> {
    Ok(Json(
        payment_refund::request_refund(&a.db, &login.roles(a.demo).outbox, owner(&a)?, &id, false)
            .await?,
    ))
}
async fn approve_refund(
    State(login): State<Arc<AccountLogin>>,
    a: Authenticated,
    Path(id): Path<String>,
) -> Result<Json<Value>, PaymentError> {
    Ok(Json(
        payment_refund::approve_refund(&a.db, &login.roles(a.demo).outbox, owner(&a)?, &id, a.demo)
            .await?,
    ))
}

use crate::domain::payments::service::payment_cash_receipt::{
    CashReceiptRequest, delete_cash_receipt, record_cash_receipt,
};

async fn record_receipt(
    State(login): State<Arc<AccountLogin>>,
    a: Authenticated,
    body: Result<Json<CashReceiptRequest>, JsonRejection>,
) -> Result<Json<Value>, PaymentError> {
    let Json(req) = body.map_err(|_| StatusCode::BAD_REQUEST)?;
    Ok(Json(
        record_cash_receipt(&a.db, &login.roles(a.demo).outbox, owner(&a)?, req).await?,
    ))
}
async fn delete_receipt(
    a: Authenticated,
    Path(id): Path<String>,
) -> Result<Json<Value>, PaymentError> {
    Ok(Json(delete_cash_receipt(&a.db, owner(&a)?, &id).await?))
}
