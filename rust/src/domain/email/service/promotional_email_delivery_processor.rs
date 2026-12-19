use super::scheduled_message_worker::{detail, text};
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
    error::{Error, Result},
};
use myscoutee_base::{
    common::{
        bootstrap::env_or,
        changes::{Changes, Subscription},
        iso, parse_exact_instant,
    },
    domain::{
        email::{Delivery, EmailSendRequest, Subscriptions, current_provider_key},
        localization::Cache,
        notifications::service::notification_rule_registry::{
            JobAdmission, JobRule, NotificationRuleRegistry,
        },
        platform::service::DeploymentSecrets,
    },
};
use std::{collections::BTreeMap, sync::Arc};
use time::{Duration, OffsetDateTime};
use tokio::time::Instant;

const RULE: &str = "promotional-email-delivery";
const ACTOR: &str = "email-delivery";
pub fn watch(stream: &Changes, registry: Arc<NotificationRuleRegistry>, labels: Cache) {
    if !std::env::var("EMAIL_ENABLED").is_ok_and(|v| v.eq_ignore_ascii_case("true")) {
        return;
    }
    stream.watch(Subscription {
        name: RULE,
        collections: vec!["emailOutbox", "notificationRuleConfigs"],
        fields: vec![
            "status",
            "scheduledAt",
            "enabled",
            "timing",
            "scheduleSlots",
        ],
        before_wakeup: None,
        disconnect: None,
        run: Arc::new(move || {
            let registry = registry.clone();
            let labels = labels.clone();
            Box::pin(async move { run(&registry, labels).await })
        }),
    });
}

async fn next_delivery(db: &Database) -> Result<Option<OffsetDateTime>> {
    let first = db
        .collection::<Document>("emailOutbox")
        .find_one(doc! {"status":"PENDING","scheduledAt":{"$ne":null}})
        .projection(doc! {"scheduledAt":1})
        .sort(doc! {"scheduledAt":1})
        .await?;
    first
        .map(|item| {
            parse_exact_instant(text(&item, "scheduledAt"))
                .ok_or_else(|| Error::custom("invalid email schedule"))
        })
        .transpose()
}

pub async fn run(
    registry: &Arc<NotificationRuleRegistry>,
    labels: Cache,
) -> Result<Option<Instant>> {
    let Some(first) = next_delivery(&registry.db).await? else {
        return Ok(None);
    };
    let now = OffsetDateTime::now_utc();
    if first > now {
        return Ok(Some(Instant::now() + (first - now).unsigned_abs()));
    }
    let batch = env_or("EMAIL_PROMOTIONS_DELIVERY_BATCH_SIZE", "25")
        .parse::<i32>()
        .unwrap_or(25)
        .max(1);
    let catalog = labels.snapshot();
    let delivery = Delivery {
        db: registry.db.clone(),
        demo: registry.demo,
        labels,
        subscriptions: Subscriptions(DeploymentSecrets),
    };
    for job in registry.configured_groups(RULE).await? {
        let Some(run) = job
            .begin(
                JobAdmission::Scheduled,
                catalog
                    .message("en", "admin.jobs.run.detail.scheduled.started")
                    .unwrap_or_default(),
                RULE,
                OffsetDateTime::now_utc(),
            )
            .await?
        else {
            continue;
        };
        let failure = detail(&catalog, "failed");
        if let Err(e) = send_pending(&job, &delivery, batch, failure).await {
            run.finish(0, "failed", failure).await?;
            return Err(e);
        }
        run.finish(
            0,
            "completed",
            catalog
                .message("en", "admin.jobs.run.detail.scheduled.completed")
                .unwrap_or_default(),
        )
        .await?;
    }
    Ok(next_delivery(&registry.db).await?.map(|at| {
        Instant::now()
            + (at - OffsetDateTime::now_utc())
                .max(Duration::minutes(1))
                .unsigned_abs()
    }))
}

async fn send_pending(job: &JobRule, delivery: &Delivery, batch: i32, failure: &str) -> Result<()> {
    let queue = delivery.db.collection::<Document>("emailOutbox");
    let mut due = doc! {"baseGroupId":job.group.as_deref(),"status":"PENDING","scheduledAt":{"$lte":iso(OffsetDateTime::now_utc())}};
    let mut rows = queue
        .find(due.clone())
        .sort(doc! {"scheduledAt":1,"createdDate":1})
        .limit(i64::from(batch))
        .projection(doc! {"_id":1})
        .await?;
    while let Some(row) = rows.try_next().await? {
        let id = row.get("_id");
        due.insert("_id", id);
        let claim = doc! {"$set":{"status":"SENDING","updatedDate":iso(OffsetDateTime::now_utc()),"updatedUser":ACTOR}};
        let Some(item) = queue.find_one_and_update(due.clone(), claim).await? else {
            continue;
        };
        let name = item
            .get_document("templateVariables")
            .ok()
            .map(|v| text(v, "product_name"))
            .unwrap_or_default();
        let request = EmailSendRequest {
            to_email: text(&item, "recipientEmail").into(),
            to_name: text(&item, "recipientName").into(),
            subject: text(&item, "subject").into(),
            html_body: item.get_str("htmlBody").unwrap_or_default().into(),
            text_body: item.get_str("textBody").unwrap_or_default().into(),
            from_email: env_or("EMAIL_FROM_EMAIL", "no-reply@myscoutee.local"),
            from_name: if name.is_empty() {
                env_or("EMAIL_FROM_NAME", "MyScoutee")
            } else {
                name.into()
            },
            reply_to: env_or("EMAIL_REPLY_TO", "support@myscoutee.local"),
            category: text(&item, "category").into(),
            metadata: ["ruleKey", "templateKey", "userId"]
                .into_iter()
                .map(|k| (k.into(), text(&item, k).into()))
                .collect::<BTreeMap<_, _>>(),
        };
        let result = delivery.send_default(request).await;
        let now = iso(OffsetDateTime::now_utc());
        let mut fields = doc! {"provider":current_provider_key(),"updatedDate":&now,"updatedUser":ACTOR,"errorMessage":""};
        match result {
            Err(_) => {
                fields.insert("status", "FAILED");
                fields.insert("errorMessage", failure);
            }
            Ok(r) if r.suppressed => {
                fields.insert("status", "UNSUBSCRIBED");
            }
            Ok(r) if r.accepted => {
                fields.insert("status", "SENT");
                fields.insert("sentDate", now);
                fields.insert("providerMessageId", r.provider_message_id.trim());
            }
            Ok(r) => {
                fields.insert("status", "FAILED");
                fields.insert("errorMessage", r.error_message.trim());
            }
        }
        queue
            .update_one(
                doc! {"_id":id,"status":"SENDING"},
                doc! {"$set":fields,"$inc":{"attemptCount":1}},
            )
            .await?;
    }
    Ok(())
}
