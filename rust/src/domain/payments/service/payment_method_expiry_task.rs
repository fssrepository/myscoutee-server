use super::{event_checkout_basket::text, payment::payment_id, saved_payment_methods::CARDS};
use mongodb::{
    Database,
    bson::{Document, doc},
    error::{Error, Result},
};
use myscoutee_base::{
    common::{
        OwnerQuery,
        changes::{Changes, Subscription},
        iso,
    },
    domain::{
        accounts::{AccountLogin, service::account_job_scopes::matching_owners},
        notifications::{
            NotificationDelivery, NotificationIntent, Outbox,
            service::notification_rule_registry::{JobAdmission, NotificationRuleRegistry},
        },
    },
};
use std::{sync::Arc, time::Duration};
use time::OffsetDateTime;
use tokio::time::Instant;

const RULE: &str = "payment-method-expiry";
const ACTOR: &str = "payment-method-expiry-task";

pub fn watch(stream: &Changes, registry: Arc<NotificationRuleRegistry>, login: Arc<AccountLogin>) {
    stream.watch(Subscription {
        name: RULE,
        collections: vec![CARDS, "notificationRuleConfigs"],
        fields: vec![
            "expiryKey",
            "status",
            "expiredNotifiedAtIso",
            "enabled",
            "timing",
            "scheduleSlots",
        ],
        before_wakeup: None,
        disconnect: None,
        run: Arc::new(move || {
            let registry = registry.clone();
            let login = login.clone();
            Box::pin(async move { run(&registry, login.roles(registry.demo).outbox).await })
        }),
    });
}

pub async fn run(
    registry: &Arc<NotificationRuleRegistry>,
    outbox: Outbox<'_>,
) -> Result<Option<Instant>> {
    let mut failure = None;
    for job in registry.configured_groups(RULE).await? {
        let now = OffsetDateTime::now_utc();
        let run = match job
            .begin(
                JobAdmission::Scheduled,
                "Scanning expired saved payment cards.",
                ACTOR,
                now,
            )
            .await
        {
            Ok(Some(run)) => run,
            Ok(None) => continue,
            Err(err) => {
                failure = Some(err);
                continue;
            }
        };
        let scoped = Outbox {
            group: job.group.as_deref(),
            ..outbox
        };
        let count = match expire_cards(&registry.db, &scoped, now.year() * 100 + now.month() as i32)
            .await
        {
            Ok(count) => count,
            Err(err) => {
                let _ = run
                    .finish(0, "failed", "Unable to expire saved payment cards.")
                    .await;
                failure = Some(err);
                continue;
            }
        };
        let detail = if count == 0 {
            "No expired saved payment cards were due.".to_owned()
        } else {
            format!("Expired and queued notifications for {count} saved payment card(s).")
        };
        if let Err(err) = run.finish(count, "completed", &detail).await {
            failure = Some(err)
        }
    }
    if let Some(err) = failure {
        return Err(err);
    }
    Ok(Some(Instant::now() + Duration::from_secs(60)))
}

async fn expire_cards(db: &Database, outbox: &Outbox<'_>, current_month: i32) -> Result<i32> {
    let cards = db.collection::<Document>(CARDS);
    let query = OwnerQuery {
        filter: doc! {"status":"active","expiryKey":{"$lt":current_month},"expiredNotifiedAtIso":null},
        sort: doc! {"expiryKey":1},
        skip: 0,
        limit: 100,
    };
    let mut count = 0;
    loop {
        let rows = query
            .find(
                &cards,
                |row| text(row, "userId"),
                |ids| matching_owners(db, outbox.routing, outbox.group, ids),
            )
            .await?;
        let before = count;
        for row in &rows {
            let uid = text(row, "userId");
            if uid.is_empty() {
                continue;
            }
            let id = payment_id(row);
            let last4 = text(row, "last4");
            let now = iso(OffsetDateTime::now_utc());
            let payload = std::collections::BTreeMap::from([
                ("paymentMethodId".into(), id.clone()),
                ("provider".into(), text(row, "provider").into()),
                ("last4".into(), last4.into()),
                (
                    "notification_title_key".into(),
                    "notification.payment.card.expired.title".into(),
                ),
                (
                    "notification_message_key".into(),
                    "notification.payment.card.expired.message".into(),
                ),
                ("notification_tone".into(), "warning".into()),
                ("notification_avatar_icon".into(), "credit_card_off".into()),
            ]);
            outbox
                .enqueue(&NotificationIntent {
                    r#type: "payment-card-expired".into(),
                    entity_type: "payment-method".into(),
                    entity_id: id.clone(),
                    recipient_scope: "payment-method-owner".into(),
                    recipient_user_ids: vec![uid.into()],
                    title: "Payment card expired".into(),
                    body: format!("Your saved card ending in {last4} has expired."),
                    click_url: "/home".into(),
                    icon_url: "/assets/logo/heart.webp".into(),
                    badge_url: "/assets/logo/heart.webp".into(),
                    tag: format!("payment-card-expired-{id}"),
                    payload,
                    created_user: ACTOR.into(),
                })
                .await
                .map_err(|e| Error::custom(e.to_string()))?;
            let result=cards.update_one(doc!{"_id":row.get("_id").cloned(),"userId":uid,"status":"active","expiredNotifiedAtIso":null},doc!{"$set":{"status":"expired","expiredNotifiedAtIso":&now,"updatedAtIso":&now},"$inc":{"version":1_i64}}).await?;
            count += result.modified_count as i32;
        }
        if rows.len() < 100 || count == before {
            return Ok(count);
        }
    }
}
