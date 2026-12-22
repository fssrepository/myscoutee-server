use crate::domain::{
    events::controller::activities_members::apply_event_removal,
    payments::{
        service::{
            event_checkout_basket_purge::expire,
            event_payment_cancellation::{self, Payments},
        },
        transport::cancellations::Checkout,
    },
};
use axum::{
    Extension, Json, Router,
    extract::{State, rejection::JsonRejection},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::post,
};
use mongodb::{
    bson::Document,
    error::{Error as DbError, Result as DbResult},
};
use myscoutee_base::{
    common::{
        bootstrap::{Databases, Error},
        transport::{Binding, Client, JobScope, Mode, Principal, Receipt, bounded, endpoint},
    },
    domain::{
        accounts::AccountLogin, chat::controller::chats::ChatState,
        notifications::service::notification_rule_registry::NotificationRuleRegistry,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::sync::Arc;

pub const MEMBERSHIPS: Binding = Binding {
    name: "checkout-memberships",
    credential: "COMMAND_TOKEN",
};
const ROOT: &str = "/_internal/v1/events/checkout-memberships";
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Command {
    scope: JobScope,
    #[serde(skip_serializing_if = "Option::is_none")]
    event_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    user_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    now_iso: Option<String>,
}
pub async fn send(
    client: &Client,
    demo: bool,
    group: Option<&str>,
    expiry: Option<(&str, &str, &str)>,
) -> DbResult<()> {
    let op = if expiry.is_some() {
        "expire"
    } else {
        "cancellations"
    };
    let q = Command {
        scope: JobScope {
            active: true,
            group_id: group.map(str::to_owned),
        },
        event_id: expiry.map(|x| x.0.into()),
        user_id: expiry.map(|x| x.1.into()),
        now_iso: expiry.map(|x| x.2.into()),
    };
    let result: Receipt = client
        .for_mode(demo)
        .post(
            &format!("{ROOT}/{op}"),
            &format!("checkout-memberships.{op}"),
            2 << 20,
            8 << 20,
            &q,
        )
        .await
        .map_err(|e| DbError::custom(e.to_string()))?;
    if !result.completed {
        return Err(DbError::custom("Unconfirmed membership operation"));
    }
    Ok(())
}

#[derive(Clone)]
struct Owner {
    login: Arc<AccountLogin>,
    chats: ChatState,
    registries: Vec<Arc<NotificationRuleRegistry>>,
    checkout: Checkout,
}
impl Owner {
    fn remove(
        &self,
    ) -> impl Fn(
        bool,
        Document,
        String,
        String,
    ) -> std::pin::Pin<Box<dyn Future<Output = DbResult<()>> + Send>>
    + Clone
    + Send
    + Sync
    + use<> {
        let login = self.login.clone();
        let state = self.chats.clone();
        let payments = Payments::Remote(self.checkout.clone());
        move |demo, profile, id, uid| {
            let login = login.clone();
            let state = state.clone();
            let payments = payments.clone();
            Box::pin(async move {
                apply_event_removal(
                    &payments,
                    &login.roles(demo).outbox,
                    &login.databases.redis,
                    &state,
                    &profile,
                    &id,
                    &uid,
                )
                .await
                .map(|_| ())
                .map_err(|status| DbError::custom(status.to_string()))
            })
        }
    }
}
async fn receive(
    State((owner, expiry)): State<(Owner, bool)>,
    Extension(p): Extension<Principal>,
    input: Result<Json<Command>, JsonRejection>,
) -> Response {
    let invalid = || {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({"code":"INVALID_REQUEST"})),
        )
            .into_response()
    };
    let Ok(Json(q)) = input else { return invalid() };
    if !q.scope.active || !q.scope.valid() {
        return invalid();
    }
    let demo = p.mode == Mode::Demo;
    let Some(registry) = owner
        .registries
        .iter()
        .find(|r| r.demo == demo || owner.login.databases.shared)
    else {
        return invalid();
    };
    let key = if expiry {
        "event-checkout-basket-purge"
    } else {
        "event-cancellation"
    };
    let unavailable = "CHECKOUT_MEMBERSHIPS_OUTCOME_UNKNOWN";
    let groups = match registry.configured_groups(key).await {
        Ok(v) => v,
        Err(e) => return endpoint::<Receipt>(Err(e.into()), unavailable),
    };
    let Some(job) = groups.into_iter().find(|j| j.group == q.scope.group_id) else {
        return invalid();
    };
    let result = if expiry {
        let (Some(id), Some(uid), Some(now)) = (q.event_id, q.user_id, q.now_iso) else {
            return invalid();
        };
        if id.is_empty()
            || uid.is_empty()
            || now.is_empty()
            || !bounded(&id, 512)
            || !bounded(&uid, 512)
            || !bounded(&now, 128)
        {
            return invalid();
        }
        let mut box_ = owner.login.roles(demo).outbox;
        box_.group = job.group.as_deref();
        expire(
            &registry.db,
            &id,
            &uid,
            &now,
            owner.checkout.keep(&box_, &uid, &id, &now),
        )
        .await
    } else {
        event_payment_cancellation::finish(
            &job,
            &owner.login,
            &Payments::Remote(owner.checkout.clone()),
            &owner.remove(),
        )
        .await
    };
    endpoint(
        result
            .map(|_| Receipt { completed: true })
            .map_err(Into::into),
        unavailable,
    )
}
pub fn routes(
    db: &Databases,
    registries: &[Arc<NotificationRuleRegistry>],
    login: Arc<AccountLogin>,
    chats: ChatState,
    checkout: Checkout,
) -> Result<Router, Error> {
    let owner = Owner {
        login,
        chats,
        registries: registries.to_vec(),
        checkout,
    };
    for registry in registries {
        let stream = if registry.demo {
            &db.demo_changes
        } else {
            &db.changes
        };
        event_payment_cancellation::watch_events(
            stream,
            registry.clone(),
            owner.login.clone(),
            Payments::Remote(owner.checkout.clone()),
            owner.remove(),
        );
    }
    MEMBERSHIPS.protect(
        Router::new()
            .route(
                &format!("{ROOT}/cancellations"),
                post(receive).with_state((owner.clone(), false)),
            )
            .route(
                &format!("{ROOT}/expire"),
                post(receive).with_state((owner, true)),
            ),
    )
}
