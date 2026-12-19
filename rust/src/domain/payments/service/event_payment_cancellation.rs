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

async fn grant_changed_terms(outbox: &Outbox<'_>, event: &Document) -> Result<()> {
    let id = text(event, "sourceId");
    let stamp = text(event, "paidTermsChangedAtIso");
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
    let users = cancellation_users(outbox.db, id, true).await?;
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

async fn refund_cancelled_event(outbox: &Outbox<'_>, event: &Document) -> Result<()> {
    let id = text(event, "sourceId");
    if id.is_empty() || !cancellation_mode_matches(event, outbox.demo) {
        return Err(Error::custom("Invalid event cancellation scope"));
    }
    let mut pending = cancellation_scope(id);
    pending.insert(
        "$and",
        vec![doc! {"$or":[{"bookingStatus":{"$ne":"cancelled"}},{"$expr":remaining_refund()}]}],
    );
    let payments = outbox.db.collection::<Document>("payments");
    let batch: Vec<Document> = payments
        .find(pending.clone())
        .limit(20)
        .await?
        .try_collect()
        .await?;
    let mut failed = false;
    for row in batch {
        if complete_event_cancellation(outbox.db, outbox.demo, &row, "event-cancelled")
            .await
            .is_err()
        {
            failed = true
        }
    }
    let paid = cancellation_users(outbox.db, id, false).await?;
    let complete = !failed
        && payments
            .find_one(pending)
            .projection(doc! {"_id":1})
            .await?
            .is_none();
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
    stream.watch(Subscription {
        name: "event-cancellations",
        collections: vec!["events", "payments"],
        fields: vec![
            "cancelledAtIso",
            "cancellationRefundsComplete",
            "paidTermsRefundsPending",
            "auditKind",
            "refundRequestedTargetAmount",
        ],
        before_wakeup: None,
        disconnect: None,
        run: Arc::new(move || {
            let registry = registry.clone();
            let login = login.clone();
            let remove = remove.clone();
            Box::pin(async move {
                run(
                    &registry,
                    login.roles(registry.demo).outbox,
                    login.databases.shared,
                    remove,
                )
                .await
            })
        }),
    });
}
async fn has_cancellation_work(db: &Database) -> Result<bool> {
    let filter = doc! {"$or":[{"cancelledAtIso":{"$ne":null},"cancellationRefundsComplete":false},{"paidTermsRefundsPending":true}]};
    Ok(db
        .collection::<Document>("events")
        .find_one(filter)
        .projection(doc! {"_id":1})
        .await?
        .is_some()
        || db
            .collection::<Document>("payments")
            .find_one(requested_cancellations())
            .projection(doc! {"_id":1})
            .await?
            .is_some())
}

pub async fn run<F: Future<Output = Result<()>> + Send>(
    registry: &Arc<NotificationRuleRegistry>,
    outbox: Outbox<'_>,
    shared: bool,
    remove: impl Fn(bool, Document, String, String) -> F + Sync,
) -> Result<Option<Instant>> {
    if !has_cancellation_work(outbox.db).await? {
        return Ok(None);
    }
    let mut failure = None;
    for job in registry.configured_groups(RULE).await? {
        let scoped = Outbox {
            group: job.group.as_deref(),
            ..outbox
        };
        if let Err(err) = cancellation_group(&job, &scoped, shared, &remove).await {
            failure = Some(err)
        }
    }
    if let Some(err) = failure {
        return Err(err);
    }
    Ok(has_cancellation_work(outbox.db)
        .await?
        .then(|| Instant::now() + Duration::from_secs(5)))
}

async fn cancellation_group<F: Future<Output = Result<()>> + Send>(
    job: &JobRule,
    outbox: &Outbox<'_>,
    shared: bool,
    remove: &(impl Fn(bool, Document, String, String) -> F + Sync),
) -> Result<()> {
    let (cancelled, changed) = cancellation_events(outbox.db, outbox.group).await?;
    let payments = outbox.db.collection::<Document>("payments");
    let requested = myscoutee_base::common::OwnerQuery {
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
    .await?;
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
                refund_cancelled_event(&cancellation_outbox(*outbox, &row, shared), &row).await
            } else {
                grant_changed_terms(outbox, &row).await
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

pub async fn queue_admin_removals(
    db: &Database,
    demo: bool,
    id: &str,
    users: &[String],
    actor: &str,
) -> Result<()> {
    if id.is_empty() || users.is_empty() {
        return Ok(());
    }
    let mut scope = cancellation_scope(id);
    scope.insert("userId", doc! {"$in":users});
    scope.insert("bookingStatus", doc! {"$ne":"cancelled"});
    scope.insert("refundRequestedTargetAmount", mongodb::bson::Bson::Null);
    let mode = if demo { "DEMO" } else { "REAL" };
    db.collection::<Document>("payments").update_many(scope,vec![doc!{"$set":{
  "refundRequestedTargetAmount":"$amount","cancellationRequestedBy":{"$literal":actor},"cancellationReason":"event-member-removed","cancellationSessionMode":mode,
  "version":{"$add":[{"$ifNull":["$version",0]},1_i64]}
 }}]).await?;
    Ok(())
}

fn requested_cancellations() -> Document {
    doc! {"auditKind":"payment","refundRequestedTargetAmount":{"$gt":0}}
}

async fn finish_requested_cancellation<F: Future<Output = Result<()>> + Send>(
    outbox: &Outbox<'_>,
    payment: &Document,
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
    complete_event_cancellation(db, outbox.demo, payment, reason)
        .await
        .map_err(|_| Error::custom("Booking refund pending"))?;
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
    let eligible = cancellation_users(db, id, true).await?;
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
    db.collection::<Document>("payments").update_one(doc!{"_id":payment.get("_id"),"bookingStatus":"cancelled","refundRequestedTargetAmount":payment.get("refundRequestedTargetAmount")},doc!{"$unset":{"refundRequestedTargetAmount":""},"$inc":{"version":1_i64}}).await?;
    Ok(())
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
