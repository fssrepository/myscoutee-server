use super::{
    event_checkout_basket::text, payment::payment_id, payment_refund::complete_event_cancellation,
};
use crate::domain::events::service::event_cancellation::{
    cancellation_events, finish_cancellation, finish_changed_terms, notify_cancellation,
    refresh_refund_eligibility,
};
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
    error::{Error, Result},
};
use myscoutee_base::{
    common::changes::{Changes, Subscription},
    domain::{
        accounts::{AccountLogin, service::account_job_scopes::matching_owners},
        notifications::{
            Outbox,
            service::notification_rule_registry::{
                JobAdmission, JobRule, NotificationRuleRegistry,
            },
        },
    },
};
use std::{collections::HashSet, sync::Arc, time::Duration};
use time::OffsetDateTime;
use tokio::time::Instant;

const RULE: &str = "event-cancellation";

fn cancellation_scope(id: &str) -> Document {
    doc! {"$or":[{"sourceId":id},{"contextEventId":id},{"slotSourceId":id}],"auditKind":"payment","amount":{"$gt":0},"status":{"$in":["authorized","approved","captured","partially_refunded","refunded"]}}
}
fn remaining_refund() -> Document {
    doc! {"$lt":[{"$ifNull":["$refundedAmount",0]},"$amount"]}
}
async fn cancellation_users(db: &Database, id: &str, eligible: bool) -> Result<Vec<String>> {
    let mut scope = cancellation_scope(id);
    if eligible {
        scope.insert("eventChangeRefundEligible", true);
    }
    let users = db
        .collection::<Document>("payments")
        .distinct("userId", scope)
        .await?;
    Ok(users
        .into_iter()
        .filter_map(|u| u.as_str().map(str::to_owned))
        .collect())
}

pub(crate) async fn grant(outbox: &Outbox<'_>, id: &str, stamp: &str) -> Result<()> {
    if id.is_empty() || stamp.is_empty() {
        return Err(Error::custom("Missing terms revision"));
    }
    let mut scope = cancellation_scope(id);
    let paid_at =
        doc! {"$ifNull":["$capturedAtIso",{"$ifNull":["$gatewayApprovedAtIso","$createdDate"]}]};
    scope.insert(
        "$expr",
        doc! {"$and":[{"$lte":[paid_at,stamp]},remaining_refund()]},
    );
    scope.insert("bookingStatus", doc! {"$ne":"cancelled"});
    scope.insert("eventChangeRefundEligible", doc! {"$ne":true});
    outbox
        .db
        .collection::<Document>("payments")
        .update_many(
            scope,
            doc! {"$set":{"eventChangeRefundEligible":true},"$inc":{"version":1_i64}},
        )
        .await?;
    Ok(())
}

#[derive(Clone)]
pub enum Payments {
    Local,
    #[cfg(feature = "transport")]
    Remote(crate::domain::payments::transport::cancellations::Checkout),
}

impl Payments {
    pub async fn queue(
        &self,
        outbox: &Outbox<'_>,
        id: &str,
        users: &[String],
        actor: &str,
    ) -> Result<()> {
        if id.is_empty() || users.is_empty() {
            return Ok(());
        }
        #[cfg(feature = "transport")]
        if let Self::Remote(client) = self {
            return client.queue(outbox, id, users, actor).await;
        }
        let mut scope = cancellation_scope(id);
        scope.insert("userId", doc! {"$in":users});
        scope.insert("bookingStatus", doc! {"$ne":"cancelled"});
        scope.insert("refundRequestedTargetAmount", mongodb::bson::Bson::Null);
        let mode = if outbox.demo { "DEMO" } else { "REAL" };
        outbox.db.collection::<Document>("payments").update_many(scope,vec![doc!{"$set":{
  "refundRequestedTargetAmount":"$amount","cancellationRequestedBy":{"$literal":actor},"cancellationReason":"event-member-removed","cancellationSessionMode":mode,
  "version":{"$add":[{"$ifNull":["$version",0]},1_i64]}
 }}]).await?;
        Ok(())
    }

    pub(crate) async fn users(
        &self,
        outbox: &Outbox<'_>,
        id: &str,
        eligible: bool,
    ) -> Result<Vec<String>> {
        match self {
            Self::Local => cancellation_users(outbox.db, id, eligible).await,
            #[cfg(feature = "transport")]
            Self::Remote(client) => client.users(outbox, id, eligible).await,
        }
    }
    pub(crate) async fn complete(
        &self,
        outbox: &Outbox<'_>,
        row: &Document,
        reason: &str,
    ) -> Result<()> {
        match self {
            Self::Local => complete_event_cancellation(outbox.db, outbox.demo, row, reason)
                .await
                .map(|_| ())
                .map_err(|_| Error::custom("Booking refund pending")),
            #[cfg(feature = "transport")]
            Self::Remote(client) => client.complete(outbox, &payment_id(row), reason).await,
        }
    }
    pub(crate) async fn acknowledge(&self, outbox: &Outbox<'_>, payment: &Document) -> Result<()> {
        #[cfg(feature = "transport")]
        if let Self::Remote(client) = self {
            return client.acknowledge(outbox, &payment_id(payment)).await;
        }
        outbox.db.collection::<Document>("payments").update_one(doc!{"_id":payment.get("_id"),"bookingStatus":"cancelled","refundRequestedTargetAmount":payment.get("refundRequestedTargetAmount")},doc!{"$unset":{"refundRequestedTargetAmount":""},"$inc":{"version":1_i64}}).await?;
        Ok(())
    }
}
async fn grant_changed_terms(
    outbox: &Outbox<'_>,
    event: &Document,
    payments: &Payments,
) -> Result<()> {
    let id = text(event, "sourceId");
    let stamp = text(event, "paidTermsChangedAtIso");
    match payments {
        Payments::Local => grant(outbox, id, stamp).await?,
        #[cfg(feature = "transport")]
        Payments::Remote(client) => client.grant(outbox, id, stamp).await?,
    }
    let users = payments.users(outbox, id, true).await?;
    finish_changed_terms(outbox, event, users).await
}

// A shared database runs once. Preserve the recorded demo mode for both
// payment processing and notifications without switching databases.
fn cancellation_outbox<'a>(outbox: Outbox<'a>, row: &Document, shared: bool) -> Outbox<'a> {
    Outbox {
        demo: outbox.demo || shared && text(row, "cancellationSessionMode") == "DEMO",
        ..outbox
    }
}

fn cancellation_mode_matches(row: &Document, demo: bool) -> bool {
    match text(row, "cancellationSessionMode") {
        "" => true,
        "DEMO" => demo,
        "REAL" => !demo,
        _ => false,
    }
}

fn pending_event(id: &str) -> Document {
    let mut pending = cancellation_scope(id);
    pending.insert(
        "$and",
        vec![doc! {"$or":[{"bookingStatus":{"$ne":"cancelled"}},{"$expr":remaining_refund()}]}],
    );
    pending
}

impl Payments {
    pub(crate) async fn pending(
        &self,
        outbox: &Outbox<'_>,
        source: Option<&str>,
    ) -> Result<Vec<Document>> {
        #[cfg(feature = "transport")]
        if let Self::Remote(client) = self {
            return client.pending(outbox, source).await;
        }
        if let Some(id) = source {
            return outbox
                .db
                .collection::<Document>("payments")
                .find(pending_event(id))
                .limit(20)
                .await?
                .try_collect()
                .await;
        }
        let payments = outbox.db.collection::<Document>("payments");
        myscoutee_base::common::OwnerQuery {
            filter: requested_cancellations(),
            sort: Document::new(),
            skip: 0,
            limit: 20,
        }
        .find(
            &payments,
            |row| text(row, "userId"),
            |ids| matching_owners(outbox.db, outbox.routing, outbox.group, ids),
        )
        .await
    }
    pub(crate) async fn has_pending(&self, outbox: &Outbox<'_>, id: &str) -> Result<bool> {
        #[cfg(feature = "transport")]
        if let Self::Remote(client) = self {
            return client.has_pending(outbox, id).await;
        }
        Ok(outbox
            .db
            .collection::<Document>("payments")
            .find_one(pending_event(id))
            .projection(doc! {"_id":1})
            .await?
            .is_some())
    }
}

#[cfg(feature = "transport")]
pub(crate) async fn cancellation_record(outbox: &Outbox<'_>, id: &str) -> Result<Document> {
    let row = super::payment_refund::payment_record(outbox.db, id)
        .await
        .map_err(|_| Error::custom("Unknown cancellation payment"))?;
    if text(&row, "auditKind") != "payment" || !cancellation_mode_matches(&row, outbox.demo) {
        return Err(Error::custom("Invalid cancellation payment"));
    }
    Ok(row)
}

#[cfg(feature = "transport")]
pub(crate) fn cancellation_view(row: Document) -> Document {
    let mut item = doc! {"id":payment_id(&row)};
    for key in [
        "userId",
        "sourceId",
        "contextEventId",
        "fulfillmentKind",
        "cancellationSessionMode",
        "cancellationReason",
        "cancellationRequestedBy",
    ] {
        item.insert(key, row.get(key).cloned().unwrap_or_default());
    }
    item
}

async fn refund_cancelled_event(
    outbox: &Outbox<'_>,
    event: &Document,
    payments: &Payments,
) -> Result<()> {
    let id = text(event, "sourceId");
    if id.is_empty() || !cancellation_mode_matches(event, outbox.demo) {
        return Err(Error::custom("Invalid event cancellation scope"));
    }
    let mut failed = false;
    for row in payments.pending(outbox, Some(id)).await? {
        if payments
            .complete(outbox, &row, "event-cancelled")
            .await
            .is_err()
        {
            failed = true
        }
    }
    let paid = payments.users(outbox, id, false).await?;
    let complete = !failed && !payments.has_pending(outbox, id).await?;
    finish_cancellation(outbox, event, paid, complete).await?;
    if failed {
        return Err(Error::custom("Event cancellation refund pending"));
    }
    Ok(())
}

pub fn watch<F: Future<Output = Result<()>> + Send + 'static>(
    stream: &Changes,
    registry: Arc<NotificationRuleRegistry>,
    login: Arc<AccountLogin>,
    remove: impl Fn(bool, Document, String, String) -> F + Send + Sync + Clone + 'static,
) {
    let local_login = login.clone();
    let local_remove = remove.clone();
    watch_payments(stream, registry.clone(), login.clone(), move |job| {
        let login = local_login.clone();
        let remove = local_remove.clone();
        async move { finish(&job, &login, &Payments::Local, &remove).await }
    });
    watch_events(stream, registry, login, Payments::Local, remove);
}

pub fn watch_events<F: Future<Output = Result<()>> + Send + 'static>(
    stream: &Changes,
    registry: Arc<NotificationRuleRegistry>,
    login: Arc<AccountLogin>,
    payments: Payments,
    remove: impl Fn(bool, Document, String, String) -> F + Send + Sync + Clone + 'static,
) {
    watch_work(stream, registry, false, move |job| {
        let login = login.clone();
        let remove = remove.clone();
        let payments = payments.clone();
        async move { finish(&job, &login, &payments, &remove).await }
    })
}
pub fn watch_payments<F: Future<Output = Result<()>> + Send + 'static>(
    stream: &Changes,
    registry: Arc<NotificationRuleRegistry>,
    login: Arc<AccountLogin>,
    wake: impl Fn(JobRule) -> F + Clone + Send + Sync + 'static,
) {
    watch_work(stream, registry, true, move |job| {
        let login = login.clone();
        let wake = wake.clone();
        async move {
            let mut outbox = login.roles(job.registry.demo).outbox;
            outbox.group = job.group.as_deref();
            if Payments::Local.pending(&outbox, None).await?.is_empty() {
                return Ok(());
            }
            wake(job).await
        }
    })
}

fn watch_work<F: Future<Output = Result<()>> + Send + 'static>(
    stream: &Changes,
    registry: Arc<NotificationRuleRegistry>,
    payment: bool,
    run: impl Fn(JobRule) -> F + Send + Sync + Clone + 'static,
) {
    let (name, collection, fields, filter) = if payment {
        (
            "payment-cancellations",
            "payments",
            vec!["auditKind", "refundRequestedTargetAmount"],
            requested_cancellations(),
        )
    } else {
        (
            "event-cancellations",
            "events",
            vec![
                "cancelledAtIso",
                "cancellationRefundsComplete",
                "paidTermsRefundsPending",
            ],
            doc! {"$or":[{"cancelledAtIso":{"$ne":null},"cancellationRefundsComplete":false},{"paidTermsRefundsPending":true}]},
        )
    };
    stream.watch(Subscription {
        name,
        collections: vec![collection],
        fields,
        before_wakeup: None,
        disconnect: None,
        run: Arc::new(move || {
            let registry = registry.clone();
            let filter = filter.clone();
            let run = run.clone();
            Box::pin(async move {
                let rows = registry.db.collection::<Document>(collection);
                let pending = || rows.find_one(filter.clone()).projection(doc! {"_id":1});
                if pending().await?.is_none() {
                    return Ok(None);
                }
                let mut failure = None;
                for job in registry.configured_groups(RULE).await? {
                    if let Err(e) = run(job).await {
                        failure = Some(e)
                    }
                }
                if let Some(e) = failure {
                    return Err(e);
                }
                Ok(pending()
                    .await?
                    .map(|_| Instant::now() + Duration::from_secs(5)))
            })
        }),
    })
}

pub async fn finish<F: Future<Output = Result<()>> + Send>(
    job: &JobRule,
    login: &AccountLogin,
    payments: &Payments,
    remove: &(impl Fn(bool, Document, String, String) -> F + Sync),
) -> Result<()> {
    let shared = login.databases.shared;
    let outbox = &Outbox {
        group: job.group.as_deref(),
        ..login.roles(job.registry.demo).outbox
    };
    let (cancelled, changed) = cancellation_events(outbox.db, outbox.group).await?;
    let requested = payments.pending(outbox, None).await?;
    if cancelled.is_empty() && changed.is_empty() && requested.is_empty() {
        return Ok(());
    }
    let Some(run) = job
        .begin(
            JobAdmission::Scheduled,
            "Scheduled processing started.",
            RULE,
            OffsetDateTime::now_utc(),
        )
        .await?
    else {
        return Ok(());
    };
    let mut failure = None;
    let mut seen = HashSet::new();
    // Cancellation takes precedence when multiple owner copies share the same source.
    for (is_cancelled, rows) in [(true, cancelled), (false, changed)] {
        for row in rows {
            if !seen.insert(text(&row, "sourceId").to_owned()) {
                continue;
            }
            let result = if is_cancelled {
                refund_cancelled_event(&cancellation_outbox(*outbox, &row, shared), &row, payments)
                    .await
            } else {
                grant_changed_terms(outbox, &row, payments).await
            };
            if let Err(err) = result {
                failure = Some(err)
            }
        }
    }
    for payment in requested {
        if let Err(err) = finish_requested_cancellation(
            &cancellation_outbox(*outbox, &payment, shared),
            &payment,
            payments,
            remove,
        )
        .await
        {
            failure = Some(err);
        }
    }
    run.finish(0, "completed", "Scheduled processing completed.")
        .await?;
    if let Some(err) = failure {
        return Err(err);
    }
    Ok(())
}

fn requested_cancellations() -> Document {
    doc! {"auditKind":"payment","refundRequestedTargetAmount":{"$gt":0}}
}

async fn finish_requested_cancellation<F: Future<Output = Result<()>> + Send>(
    outbox: &Outbox<'_>,
    payment: &Document,
    payments: &Payments,
    remove: &(impl Fn(bool, Document, String, String) -> F + Sync),
) -> Result<()> {
    let mut id = text(payment, "sourceId");
    let uid = text(payment, "userId");
    if text(payment, "fulfillmentKind") == "client" && !text(payment, "contextEventId").is_empty() {
        id = text(payment, "contextEventId")
    }
    let reason = match text(payment, "cancellationReason") {
        "" => "event-terms-changed",
        s => s,
    };
    let actor = if reason == "event-member-removed" {
        text(payment, "cancellationRequestedBy")
    } else {
        uid
    };
    if [uid, id, actor].contains(&"") || !cancellation_mode_matches(payment, outbox.demo) {
        return Err(Error::custom("Invalid booking cancellation scope"));
    }
    let db = outbox.db;
    payments.complete(outbox, payment, reason).await?;
    let current = db
        .collection::<Document>("activityMembers")
        .find_one(doc! {"ownerType":"event","ownerId":id,"userId":uid})
        .projection(doc! {"status":1})
        .await?;
    if current.is_some_and(|row| text(&row, "status") != "deleted") {
        let profile = db
            .collection::<Document>("users")
            .find_one(doc! {"userId":actor})
            .await?
            .ok_or_else(|| Error::custom("Missing cancellation actor"))?;
        remove(outbox.demo, profile, id.into(), uid.into()).await?;
    }
    let eligible = payments.users(outbox, id, true).await?;
    refresh_refund_eligibility(db, id, &eligible).await?;
    notify_cancellation(
        outbox,
        id,
        "",
        &[uid.to_owned()],
        "event-booking-cancelled",
        &format!("payment-{}", payment_id(payment)),
        uid,
    )
    .await?;
    payments.acknowledge(outbox, payment).await
}

pub async fn request_participant_cancellation(
    outbox: &Outbox<'_>,
    id: &str,
    uid: &str,
) -> std::result::Result<(), super::payment::PaymentError> {
    let mut scope = cancellation_scope(id);
    scope.insert("userId", uid);
    scope.insert("eventChangeRefundEligible", true);
    let rows: Vec<Document> = outbox
        .db
        .collection::<Document>("payments")
        .find(scope)
        .projection(doc! {"_id":1})
        .await?
        .try_collect()
        .await?;
    if rows.is_empty() {
        return Err(axum::http::StatusCode::CONFLICT.into());
    }
    for row in rows {
        super::payment_refund::request_refund(outbox.db, outbox, uid, &payment_id(&row), true)
            .await?;
    }
    Ok(())
}
