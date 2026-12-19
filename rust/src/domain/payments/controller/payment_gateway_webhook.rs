use crate::domain::{
    accounts::service::user_activity_counters::refresh_event_counters,
    affinity::service::affinity_recompute_task::event_members_changed,
    chat::service::resource_conversation::{post_system_message, sync_main_event_chat},
    events::service::{event_invite_notification::notify_joined, event_join::JoinOutcome},
    payments::service::{
        event_checkout_join::{EventActionRequest, fulfill_webhook, join_checkout},
        payment::PaymentError,
        payment_gateway_webhook::{barion_webhook, stripe_webhook},
    },
};
use axum::{
    Extension, Form, Json, Router,
    body::Bytes,
    extract::{
        Query, State,
        rejection::{FormRejection, JsonRejection},
    },
    http::{HeaderMap, StatusCode},
    routing::post,
};
use mongodb::bson::Document;
use myscoutee_base::{
    common::{
        bootstrap::{header, is_demo},
        first_non_blank,
    },
    domain::{
        accounts::{AccountLogin, auth::Authenticated},
        chat::controller::chats::ChatState,
    },
};
use serde::Deserialize;
use serde_json::Value;
use std::sync::Arc;
const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;

pub fn routes(login: Arc<AccountLogin>, state: ChatState) -> Router {
    Router::new()
        .route("/activities/events/join", post(join))
        .route("/activities/events/checkout/pay", post(pay_checkout))
        .route("/payment/webhooks/stripe", post(stripe))
        .route("/payment/webhooks/barion", post(barion))
        .layer(Extension(state))
        .with_state(login)
}

async fn join(
    State(login): State<Arc<AccountLogin>>,
    Extension(state): Extension<ChatState>,
    a: Authenticated,
    body: Result<Json<EventActionRequest>, JsonRejection>,
) -> Result<Json<Value>, PaymentError> {
    let Json(req) = body.map_err(|_| StatusCode::BAD_REQUEST)?;
    let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    let result = join_checkout(&a.db, a.demo, user, &login.roles(a.demo).outbox, req).await?;
    publish_join(&login, state, a.demo, user, &result).await?;
    Ok(Json(result.result))
}

#[derive(Deserialize)]
struct Provider {
    provider: Option<String>,
}
async fn pay_checkout(
    State(login): State<Arc<AccountLogin>>,
    Extension(state): Extension<ChatState>,
    a: Authenticated,
    Query(q): Query<Provider>,
    body: Result<
        Json<crate::domain::payments::service::event_checkout_pay::EventPaymentRequest>,
        JsonRejection,
    >,
) -> Result<axum::response::Response, PaymentError> {
    use axum::response::IntoResponse;
    let Json(req) = body.map_err(|_| StatusCode::BAD_REQUEST)?;
    let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    let result = crate::domain::payments::service::event_checkout_pay::pay_event_checkout(
        &a.db,
        a.demo,
        user,
        &login.roles(a.demo).outbox,
        req,
        q.provider.as_deref().unwrap_or_default(),
    )
    .await?;
    let Some(result) = result else {
        return Ok(StatusCode::OK.into_response());
    };
    publish_join(&login, state, a.demo, user, &result).await?;
    Ok(Json(result.result).into_response())
}
async fn stripe(
    State(login): State<Arc<AccountLogin>>,
    Extension(state): Extension<ChatState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<(), PaymentError> {
    let demo = is_demo(&headers, "");
    let payment = stripe_webhook(
        login.databases.select(&headers, ""),
        demo,
        &body,
        header(&headers, "stripe-signature"),
    )
    .await?;
    fulfill(&login, state, demo, payment).await
}

#[derive(Default, Deserialize)]
struct BarionId {
    #[serde(rename = "PaymentId")]
    upper: Option<String>,
    #[serde(rename = "paymentId")]
    lower: Option<String>,
}
async fn barion(
    State(login): State<Arc<AccountLogin>>,
    Extension(state): Extension<ChatState>,
    headers: HeaderMap,
    Query(query): Query<BarionId>,
    body: Result<Form<BarionId>, FormRejection>,
) -> Result<(), PaymentError> {
    let form = body.map(|Form(v)| v).unwrap_or_default();
    let id = first_non_blank([
        query.upper.as_deref().unwrap_or_default(),
        form.upper.as_deref().unwrap_or_default(),
        query.lower.as_deref().unwrap_or_default(),
        form.lower.as_deref().unwrap_or_default(),
    ])
    .ok_or(StatusCode::BAD_REQUEST)?;
    let demo = is_demo(&headers, "");
    let payment = barion_webhook(login.databases.select(&headers, ""), demo, id).await?;
    fulfill(&login, state, demo, payment).await
}

async fn fulfill(
    login: &AccountLogin,
    state: ChatState,
    demo: bool,
    payment: Option<Document>,
) -> Result<(), PaymentError> {
    if let Some(p) = payment {
        let outbox = login.roles(demo).outbox;
        if let Some((user, joined)) = fulfill_webhook(outbox.db, demo, &outbox, &p).await? {
            publish_join(login, state, demo, &user, &joined).await?;
        }
    }
    Ok(())
}

async fn publish_join(
    login: &AccountLogin,
    state: ChatState,
    demo: bool,
    user: &Document,
    joined: &JoinOutcome,
) -> Result<(), StatusCode> {
    if joined.changed.is_empty() {
        return Ok(());
    }
    let uid = user.get_str("userId").map_err(|_| STORAGE)?;
    let outbox = login.roles(demo).outbox;
    let db = outbox.db;
    let mut affected = joined.promoted.clone();
    affected.push(uid.to_owned());
    refresh_event_counters(db, &affected)
        .await
        .map_err(|_| STORAGE)?;
    for id in &joined.changed {
        event_members_changed(db, id, uid)
            .await
            .map_err(|_| STORAGE)?;
    }
    for notice in &joined.notices {
        let id = notice.event.get_str("sourceId").map_err(|_| STORAGE)?;
        let chat = state
            .clone()
            .for_profile(db, &login.databases.redis, demo, user);
        sync_main_event_chat(&chat, &notice.event, &notice.accepted).await?;
        post_system_message(
            &chat,
            id,
            &format!("{} joined the event.", notice.member_name),
            "member-joined",
        )
        .await?;
        notify_joined(&outbox, notice, uid).await?;
    }
    Ok(())
}
