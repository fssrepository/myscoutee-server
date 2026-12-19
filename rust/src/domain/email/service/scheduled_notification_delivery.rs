use super::scheduled_message_worker::{ACTOR, TaskResult, delivery_record, detail, text};
use crate::domain::events::service::activities_members::notification_audience;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
    error::{Error, Result},
};
use myscoutee_base::{
    common::{distinct_ids, first_non_blank, iso},
    domain::{
        email::{self, Links, Variables},
        localization::Catalog,
        notifications::{NotificationDelivery, NotificationIntent, Outbox},
        platform::service::branding,
    },
};
use std::collections::BTreeMap;
use time::OffsetDateTime;
use uuid::Uuid;

pub(super) async fn enabled_template(
    db: &Database,
    task: &Document,
    collection: &str,
    key: &str,
) -> Result<Option<Document>> {
    if key.is_empty() {
        return Ok(None);
    }
    db.collection::<Document>(collection)
        .find_one(doc! {"baseGroupId":task.get("baseGroupId"),"templateKey":key,"enabled":true})
        .await
}

fn put(vars: &mut Variables, key: &str, value: &str) {
    if !value.trim().is_empty() {
        vars.insert(key.into(), Some(value.trim().into()));
    }
}
fn var<'a>(vars: &'a Variables, key: &str, default: &'a str) -> &'a str {
    vars.get(key)
        .and_then(|v| v.as_deref())
        .filter(|v| !v.is_empty())
        .unwrap_or(default)
}
fn event_variables(
    task: &Document,
    payload: &Document,
    labels: &Catalog,
    stage: bool,
    base: &str,
) -> Variables {
    let mut vars = Variables::new();
    put(&mut vars, "event_title", text(payload, "eventTitle"));
    put(
        &mut vars,
        "cta_label",
        labels
            .message("en", "notification.event.open")
            .unwrap_or_default(),
    );
    put(&mut vars, "cta_url", &format!("{base}/game"));
    if stage {
        put(&mut vars, "stage_name", text(payload, "stageName"));
        put(
            &mut vars,
            "stage_start_at",
            text(payload, "stageStartAtIso"),
        );
        put(&mut vars, "lead_minutes", text(payload, "leadMinutes"));
    } else {
        let reasons = distinct_ids(text(payload, "changeReasons").split(','));
        let has = |reason: &str| reasons.iter().any(|r| r == reason);
        let key = if has("under-review") {
            "notification.event.under.review.message"
        } else if has("modified") {
            "notification.event.available.again.message"
        } else {
            ""
        };
        let (summary, tone, kind) = if has("deleted") {
            (
                "notification.event.change.deleted",
                "danger",
                "event-deleted",
            )
        } else if has("under-review") {
            (key, "warning", "event-under-review")
        } else if has("modified") {
            (key, "success", "event-modified")
        } else {
            (
                if has("unpublished") {
                    "notification.event.change.unpublished"
                } else if has("schedule") {
                    "notification.event.change.schedule"
                } else if has("sub-events") {
                    "notification.event.change.stages"
                } else {
                    "notification.event.change.details"
                },
                "info",
                "event-details-changed",
            )
        };
        put(
            &mut vars,
            "change_summary",
            labels.message("en", summary).unwrap_or_default(),
        );
        put(&mut vars, "notification_message_key", key);
        put(&mut vars, "notification_tone", tone);
        put(&mut vars, "notification_kind", kind);
        put(&mut vars, "notification_source_type", "event");
        put(&mut vars, "notification_source_id", text(task, "eventId"));
        put(
            &mut vars,
            "notification_recipient_scope",
            first_non_blank([text(payload, "recipientScope"), "event-participants"]).unwrap(),
        );
    }
    vars
}
pub(super) async fn send_notification(
    outbox: &Outbox<'_>,
    user: &Document,
    template: &Document,
    vars: &Variables,
    rule: &str,
    base: &str,
) -> Result<bool> {
    let uid = text(user, "userId");
    let render = |k: &str| {
        email::render_text(text(template, k), vars)
            .trim()
            .to_owned()
    };
    let title = render("titleTemplate");
    let body = render("bodyTemplate");
    if uid.is_empty() || title.is_empty() || body.is_empty() {
        return Ok(false);
    }
    let click = first_non_blank([text(template, "ctaPath"), "/game"]).unwrap();
    let click_url = if click.starts_with("https://") || click.starts_with("http://") {
        click.to_owned()
    } else {
        format!("{base}/{}", click.strip_prefix('/').unwrap_or(click))
    };
    let key = text(template, "templateKey");
    let mut payload = BTreeMap::from([
        ("ruleKey".to_owned(), rule.to_owned()),
        ("templateKey".to_owned(), key.to_owned()),
        (
            "timestampMillis".to_owned(),
            (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000).to_string(),
        ),
    ]);
    for k in [
        "productName",
        "product_name",
        "productLogoUrl",
        "product_logo_url",
        "productBrandingRevision",
        "product_branding_revision",
        "notification_tone",
        "notification_message_key",
    ] {
        let v = var(vars, k, "");
        if !v.is_empty() {
            payload.insert(k.into(), v.into());
        }
    }
    outbox
        .enqueue(&NotificationIntent {
            r#type: var(vars, "notification_kind", "scheduled-template").into(),
            entity_type: var(vars, "notification_source_type", "notification-template").into(),
            entity_id: var(vars, "notification_source_id", key).into(),
            recipient_scope: var(vars, "notification_recipient_scope", "scheduled-user").into(),
            recipient_user_ids: vec![uid.into()],
            title,
            body,
            click_url,
            icon_url: render("iconUrl"),
            badge_url: render("badgeUrl"),
            tag: format!("scheduled-{}", if rule.is_empty() { key } else { rule }),
            payload,
            created_user: "notification-scheduler".into(),
        })
        .await
        .map(|v| v.is_some())
        .map_err(|e| Error::custom(e.to_string()))
}
pub(super) fn template_email(
    task: &Document,
    user: &Document,
    template: &Document,
    vars: Variables,
    now: &str,
    category: &str,
    actor: &str,
) -> Option<Document> {
    let subject = email::render_subject(text(template, "subjectTemplate"), &vars);
    let html = email::render_html(template.get_str("htmlTemplate").unwrap_or_default(), &vars);
    let body = email::render_text(template.get_str("textTemplate").unwrap_or_default(), &vars);
    if subject.trim().is_empty() || (html.trim().is_empty() && body.trim().is_empty()) {
        return None;
    }
    let fields = vars
        .into_iter()
        .map(|(key, value)| (key, mongodb::bson::Bson::String(value.unwrap_or_default())))
        .collect::<Document>();
    Some(
        doc! {"syncKey":Uuid::new_v4().to_string(),"baseGroupId":task.get("baseGroupId"),"userId":text(user,"userId"),"recipientEmail":text(user,"email"),"recipientName":text(user,"name"),
        "templateKey":text(template,"templateKey"),"ruleKey":text(task,"taskKey"),"category":category,"provider":email::current_provider_key(),
        "status":"PENDING","subject":subject.trim(),"htmlBody":html,"textBody":body,"templateVariables":fields,"scheduledAt":now,"attemptCount":0,
        "createdDate":now,"createdUser":actor,"updatedDate":now,"updatedUser":actor},
    )
}

pub(super) async fn deliver_event(
    task: &Document,
    payload: &Document,
    outbox: &Outbox<'_>,
    labels: &Catalog,
    run_id: &str,
) -> Result<TaskResult> {
    let stage = text(task, "actionKey") == "event.stage.reminder";
    let event_id = text(task, "eventId");
    let mut result = TaskResult {
        status: "completed",
        ..Default::default()
    };
    let mut ids = if stage {
        vec![]
    } else {
        distinct_ids(text(payload, "audienceUserIds").split(','))
    };
    let db = outbox.db;
    if ids.is_empty() && !event_id.is_empty() {
        ids = notification_audience(db, event_id, if stage { "accepted" } else { "all" }).await?;
    }
    if ids.is_empty() {
        result.detail = detail(
            labels,
            if !stage {
                "no.audience"
            } else if event_id.is_empty() {
                result.status = "skipped";
                "no.event"
            } else {
                "no.stage.members"
            },
        )
        .into();
        return Ok(result);
    }
    let notification = enabled_template(
        db,
        task,
        "notificationTemplates",
        text(task, "notificationTemplateKey"),
    )
    .await?;
    let letter = if std::env::var("EMAIL_ENABLED").is_ok_and(|v| v.eq_ignore_ascii_case("true")) {
        enabled_template(db, task, "emailTemplates", text(task, "emailTemplateKey")).await?
    } else {
        None
    };
    let (mut common, base) = message_branding(db).await?;
    let base = base.as_str();
    common.extend(event_variables(task, payload, labels, stage, base));
    let now = iso(OffsetDateTime::now_utc());
    let filter = doc! {"userId":{"$in":ids},"status":{"$ne":"D"},"profileStatus":{"$ne":"deleted"}};
    let mut users = db
        .collection::<Document>("users")
        .find(filter)
        .projection(doc! {"userId":1,"email":1,"name":1})
        .await?;
    let mut records = Vec::new();
    let mut letters = Vec::new();
    while let Some(user) = users.try_next().await? {
        let mut vars = common.clone();
        let name = text(&user, "name");
        put(&mut vars, "user_name", name);
        put(
            &mut vars,
            "user_first_name",
            name.split(' ').next().unwrap_or_default(),
        );
        let accepted = if let Some(template) = &notification {
            send_notification(outbox, &user, template, &vars, text(task, "taskKey"), base).await?
        } else {
            false
        };
        let mut audit = |channel: &str, status: &str, key: &str| {
            records.push(delivery_record(
                run_id,
                task,
                &user,
                channel,
                status,
                detail(labels, key),
            ))
        };
        if accepted {
            result.notifications += 1;
            result.count += 1;
            audit("notification", "sent", "sent");
            if outbox.firebase {
                continue;
            }
        }
        let Some(template) = letter.as_ref().filter(|_| !text(&user, "email").is_empty()) else {
            if !accepted {
                result.failed += 1;
                audit("none", "skipped", "skipped");
            }
            continue;
        };
        let Some(item) = template_email(task, &user, template, vars, &now, "event", ACTOR) else {
            result.failed += 1;
            audit("email", "failed", "empty");
            continue;
        };
        letters.push(item);
        if !accepted {
            result.count += 1
        }
        result.emails += 1;
        audit("email", "queued", "queued");
    }
    if !records.is_empty() {
        db.collection::<Document>("scheduledMessageDeliveries")
            .insert_many(records)
            .await?;
    }
    if !letters.is_empty() {
        db.collection::<Document>("emailOutbox")
            .insert_many(letters)
            .await?;
    }
    result.detail = detail(
        labels,
        if stage {
            "stage.summary"
        } else {
            "change.summary"
        },
    )
    .replace("{sent}", &result.notifications.to_string())
    .replace("{queued}", &result.emails.to_string())
    .replace("{skipped}", &result.failed.to_string());
    Ok(result)
}

pub(super) async fn message_branding(db: &Database) -> Result<(Variables, String)> {
    let brand = branding(db)
        .await
        .map_err(|e| Error::custom(e.to_string()))?;
    let base = email::Subscriptions(())
        .base_url()
        .await
        .map_err(|e| Error::custom(e.to_string()))?
        .unwrap_or_default();
    let base = first_non_blank([base.trim_end_matches('/'), "http://localhost:4200"]).unwrap();
    let mut common = Variables::new();
    for (keys, value) in [
        (["productName", "product_name"], brand.product_name),
        (["productLogoUrl", "product_logo_url"], brand.logo_url),
        (
            ["productBrandingRevision", "product_branding_revision"],
            brand.revision.to_string(),
        ),
    ] {
        for key in keys {
            common.insert(key.into(), Some(value.clone()));
        }
    }
    Ok((common, base.into()))
}
