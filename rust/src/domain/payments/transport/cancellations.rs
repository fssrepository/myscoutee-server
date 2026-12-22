use crate::domain::payments::service::{
    event_checkout_basket::load_basket,
    event_payment_cancellation::{Payments, cancellation_record, cancellation_view, grant},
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
        bootstrap::Error,
        transport::{Binding, Client, JobScope, Mode, Principal, Receipt, bounded, endpoint},
    },
    domain::{accounts::AccountLogin, notifications::Outbox},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::sync::Arc;

const REQUESTS: Binding = Binding {
    name: "event-payment-cancellations",
    credential: "COMMAND_TOKEN",
};
const REFUNDS: Binding = Binding {
    name: "event-payments",
    credential: "COMMAND_TOKEN",
};
const BASKETS: Binding = Binding {
    name: "checkout-baskets",
    credential: "COMMAND_TOKEN",
};
const ROOT: &str = "/_internal/v1/payments";

#[derive(Deserialize, Serialize, Default)]
#[serde(rename_all = "camelCase")]
struct Command {
    scope: JobScope,
    #[serde(skip_serializing_if = "Option::is_none")]
    source_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    user_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    actor_user_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    user_ids: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    payment_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stamp: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
}
impl Command {
    fn valid(&self, op: &str) -> bool {
        let id = |s: &Option<String>| {
            s.as_deref()
                .is_some_and(|s| !s.trim().is_empty() && bounded(s, 512))
        };
        self.scope.valid()
            && (self.scope.active || op == "queue")
            && match op {
                "pending" => true,
                "queue" => {
                    id(&self.source_id)
                        && id(&self.actor_user_id)
                        && self.user_ids.as_ref().is_some_and(|ids| {
                            ids.len() <= 4096
                                && ids.iter().all(|s| !s.trim().is_empty() && bounded(s, 512))
                        })
                }
                "complete" | "acknowledge" => {
                    id(&self.payment_id) && self.reason.as_deref().is_none_or(|s| bounded(s, 512))
                }
                "basket" => id(&self.user_id) && id(&self.source_id),
                "grant" => {
                    id(&self.source_id)
                        && self
                            .stamp
                            .as_deref()
                            .is_some_and(|s| !s.is_empty() && bounded(s, 128))
                }
                _ => id(&self.source_id),
            }
    }
}
#[derive(Deserialize, Serialize)]
struct Decision {
    value: bool,
}

async fn execute(outbox: &Outbox<'_>, op: &str, q: &Command) -> Result<Value, Error> {
    let id = q.source_id.as_deref().unwrap_or_default();
    let owner = Payments::Local;
    match op {
        "pending" | "event-pending" => Ok(json!(
            owner
                .pending(outbox, (op == "event-pending").then_some(id))
                .await?
                .into_iter()
                .map(cancellation_view)
                .collect::<Vec<_>>()
        )),
        "participants" | "eligible-users" => Ok(json!(
            owner.users(outbox, id, op == "eligible-users").await?
        )),
        "has-pending" => Ok(json!(Decision {
            value: owner.has_pending(outbox, id).await?
        })),
        "basket" => Ok(
            json!({"resolved":true,"value":load_basket(outbox.db,q.user_id.as_deref().unwrap_or_default(),id).await?}),
        ),
        _ => {
            if op == "queue" {
                owner
                    .queue(
                        outbox,
                        id,
                        q.user_ids.as_deref().unwrap_or_default(),
                        q.actor_user_id.as_deref().unwrap_or_default(),
                    )
                    .await?;
            } else if op == "grant" {
                grant(outbox, id, q.stamp.as_deref().unwrap_or_default()).await?
            } else {
                let row = cancellation_record(outbox, q.payment_id.as_deref().unwrap_or_default())
                    .await?;
                if op == "complete" {
                    owner
                        .complete(outbox, &row, q.reason.as_deref().unwrap_or_default())
                        .await?
                } else {
                    owner.acknowledge(outbox, &row).await?
                }
            }
            Ok(json!(Receipt { completed: true }))
        }
    }
}
async fn receive(
    State((login, op)): State<(Arc<AccountLogin>, &'static str)>,
    Extension(p): Extension<Principal>,
    input: Result<Json<Command>, JsonRejection>,
) -> Response {
    match input {
        Ok(Json(q)) if q.valid(op) => {
            let mut outbox = login.roles(p.mode == Mode::Demo).outbox;
            outbox.group = q.scope.group_id.as_deref();
            endpoint(
                execute(&outbox, op, &q).await,
                "EVENT_PAYMENT_CANCELLATIONS_UNAVAILABLE",
            )
        }
        _ => (
            StatusCode::BAD_REQUEST,
            Json(json!({"code":"INVALID_REQUEST"})),
        )
            .into_response(),
    }
}
pub fn routes(login: Arc<AccountLogin>) -> Result<Router, Error> {
    let mut app = Router::new();
    for (binding, ops) in [
        (
            REQUESTS,
            &[
                "queue",
                "pending",
                "event-pending",
                "participants",
                "eligible-users",
                "grant",
                "has-pending",
                "acknowledge",
            ][..],
        ),
        (REFUNDS, &["complete"]),
        (BASKETS, &["basket"]),
    ] {
        let mut router = Router::new();
        for &op in ops {
            router = router.route(
                &format!("{ROOT}/{}/{op}", binding.name),
                post(receive).with_state((login.clone(), op)),
            );
        }
        app = app.merge(binding.protect(router)?)
    }
    Ok(app)
}

#[derive(Clone)]
pub struct Checkout {
    requests: Arc<Client>,
    refunds: Arc<Client>,
    baskets: Arc<Client>,
}
impl Checkout {
    pub fn new() -> Result<Self, Error> {
        Ok(Self {
            requests: REQUESTS.client()?,
            refunds: REFUNDS.client()?,
            baskets: BASKETS.client()?,
        })
    }
    async fn call<T: DeserializeOwned>(
        &self,
        outbox: &Outbox<'_>,
        op: &str,
        mut q: Command,
    ) -> DbResult<T> {
        q.scope = JobScope {
            active: op != "queue" || outbox.group.is_some(),
            group_id: outbox.group.map(str::to_owned),
        };
        if !q.valid(op) {
            return Err(DbError::custom("Invalid checkout command"));
        }
        let (client, name) = match op {
            "complete" => (&self.refunds, REFUNDS.name),
            "basket" => (&self.baskets, BASKETS.name),
            _ => (&self.requests, REQUESTS.name),
        };
        client
            .for_mode(outbox.demo)
            .post(
                &format!("{ROOT}/{name}/{op}"),
                &format!("{name}.{op}"),
                2 << 20,
                8 << 20,
                &q,
            )
            .await
            .map_err(|e| DbError::custom(e.to_string()))
    }
    async fn command(&self, outbox: &Outbox<'_>, op: &str, q: Command) -> DbResult<()> {
        let r: Receipt = self.call(outbox, op, q).await?;
        if !r.completed {
            return Err(DbError::custom("Unconfirmed payment operation"));
        }
        Ok(())
    }
    pub(crate) async fn queue(
        &self,
        outbox: &Outbox<'_>,
        id: &str,
        users: &[String],
        actor: &str,
    ) -> DbResult<()> {
        self.command(
            outbox,
            "queue",
            Command {
                source_id: Some(id.into()),
                actor_user_id: Some(actor.into()),
                user_ids: Some(users.to_vec()),
                ..Default::default()
            },
        )
        .await
    }
    pub(crate) async fn pending(
        &self,
        outbox: &Outbox<'_>,
        source: Option<&str>,
    ) -> DbResult<Vec<Document>> {
        let op = if source.is_some() {
            "event-pending"
        } else {
            "pending"
        };
        let mut rows: Vec<Document> = self
            .call(
                outbox,
                op,
                Command {
                    source_id: source.map(str::to_owned),
                    ..Default::default()
                },
            )
            .await?;
        for row in &mut rows {
            let id = row
                .get_str("id")
                .ok()
                .filter(|v| !v.is_empty())
                .ok_or_else(|| DbError::custom("Missing payment identifier"))?
                .to_owned();
            row.insert("_id", id);
        }
        Ok(rows)
    }
    pub(crate) async fn complete(
        &self,
        outbox: &Outbox<'_>,
        id: &str,
        reason: &str,
    ) -> DbResult<()> {
        self.command(
            outbox,
            "complete",
            Command {
                payment_id: Some(id.into()),
                reason: Some(reason.into()),
                ..Default::default()
            },
        )
        .await
    }
    pub(crate) async fn acknowledge(&self, outbox: &Outbox<'_>, id: &str) -> DbResult<()> {
        self.command(
            outbox,
            "acknowledge",
            Command {
                payment_id: Some(id.into()),
                ..Default::default()
            },
        )
        .await
    }
    pub(crate) async fn grant(&self, outbox: &Outbox<'_>, id: &str, stamp: &str) -> DbResult<()> {
        self.command(
            outbox,
            "grant",
            Command {
                source_id: Some(id.into()),
                stamp: Some(stamp.into()),
                ..Default::default()
            },
        )
        .await
    }
    pub(crate) async fn users(
        &self,
        outbox: &Outbox<'_>,
        id: &str,
        eligible: bool,
    ) -> DbResult<Vec<String>> {
        self.call(
            outbox,
            if eligible {
                "eligible-users"
            } else {
                "participants"
            },
            Command {
                source_id: Some(id.into()),
                ..Default::default()
            },
        )
        .await
    }
    pub(crate) async fn has_pending(&self, outbox: &Outbox<'_>, id: &str) -> DbResult<bool> {
        let answer: Decision = self
            .call(
                outbox,
                "has-pending",
                Command {
                    source_id: Some(id.into()),
                    ..Default::default()
                },
            )
            .await?;
        Ok(answer.value)
    }
    pub(crate) async fn keep(
        &self,
        outbox: &Outbox<'_>,
        uid: &str,
        id: &str,
        now: &str,
    ) -> DbResult<bool> {
        #[derive(Deserialize)]
        struct Basket {
            items: Vec<Item>,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Item {
            status: String,
            expires_at_iso: Option<String>,
        }
        #[derive(Deserialize)]
        struct Reply {
            resolved: bool,
            value: Option<Basket>,
        }
        let result: Reply = self
            .call(
                outbox,
                "basket",
                Command {
                    source_id: Some(id.into()),
                    user_id: Some(uid.into()),
                    ..Default::default()
                },
            )
            .await?;
        if !result.resolved {
            return Err(DbError::custom("Cannot resolve checkout basket"));
        }
        Ok(result.value.is_some_and(|v| {
            v.items
                .iter()
                .any(|i| i.status == "pay" || i.expires_at_iso.as_deref().is_some_and(|s| s > now))
        }))
    }
}
