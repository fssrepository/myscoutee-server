use super::{
    activities_members::text,
    event_job_queries::event_owned,
    event_watch::{SUBSCRIPTIONS, watch_availability, watch_events, watch_member, watch_visible},
};
use crate::domain::accounts::service::user_activity_counters::refresh_event_counters;
use futures_util::TryStreamExt;
use mongodb::{
    bson::{Bson, Document, doc},
    error::{Error, Result},
};
use myscoutee_base::{
    common::{
        changes::{Changes, Subscription},
        distinct_ids, iso,
    },
    domain::{
        accounts::{AccountLogin, count},
        notifications::{
            NotificationDelivery, NotificationIntent, Outbox,
            service::notification_rule_registry::NotificationRuleRegistry,
        },
    },
};
use std::{sync::Arc, time::Duration};

use time::OffsetDateTime;
use tokio::time::Instant;

const RULE: &str = "event-watchlist";

pub fn watch(stream: &Changes, registry: Arc<NotificationRuleRegistry>, login: Arc<AccountLogin>) {
    stream.watch(Subscription {
        name: RULE,
        collections: vec![SUBSCRIPTIONS, "notificationRuleConfigs"],
        fields: vec!["eventId", "enabled", "timing", "scheduleSlots"],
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
    if registry
        .db
        .collection::<Document>(SUBSCRIPTIONS)
        .find_one(doc! {})
        .projection(doc! {"_id":1})
        .await?
        .is_none()
    {
        return Ok(None);
    }
    super::event_scheduler::run_scheduled_groups(
        registry,
        outbox,
        RULE,
        "Unable to check event availability.",
        check_availability,
    )
    .await?;
    Ok(Some(Instant::now() + Duration::from_secs(60)))
}

async fn check_availability(outbox: &Outbox<'_>) -> Result<()> {
    let db = outbox.db;
    let group = outbox.group;
    let c = db.collection::<Document>(SUBSCRIPTIONS);
    let rows: Vec<Document> = c
        .aggregate(event_owned(db, group, "eventId").await?)
        .await?
        .try_collect()
        .await?;
    let ids = distinct_ids(rows.iter().map(|r| text(r, "eventId")));
    let events = watch_events(db, &ids).await?;
    let now = iso(OffsetDateTime::now_utc());
    let mut redundant = vec![];
    let mut users = vec![];
    for row in &rows {
        let Some(event) = events.get(text(row, "eventId")) else {
            continue;
        };
        let uid = text(row, "userId");
        let Some(key) = row.get("_id") else { continue };
        if watch_member(event, uid) {
            redundant.push(key.clone());
            users.push(uid);
            continue;
        }
        let (full, capacity) = watch_availability(event);
        let previous = match row.get("lastObservedAvailableCapacity") {
            None | Some(Bson::Null) => None,
            _ => Some(count(row, "lastObservedAvailableCapacity") as i32),
        };
        let increased = previous.map_or(
            row.get_bool("lastObservedFull") == Ok(true) && !full,
            |old| capacity > old,
        );
        if increased
            && watch_visible(db, event, uid)
                .await
                .map_err(|e| Error::custom(e.to_string()))?
        {
            notify_availability(outbox, event, uid).await?;
        }
        if previous == Some(capacity) && row.get_bool("lastObservedFull") == Ok(full) {
            continue;
        }
        c.update_one(doc!{"_id":key},doc!{"$set":{"lastObservedFull":full,"lastObservedAvailableCapacity":capacity,"updatedDate":&now,"updatedUser":RULE}}).await?;
    }
    if !redundant.is_empty() {
        c.delete_many(doc! {"_id":{"$in":redundant}}).await?;
        refresh_event_counters(db, &distinct_ids(users)).await?;
    }
    Ok(())
}

async fn notify_availability(
    outbox: &impl NotificationDelivery,
    event: &Document,
    uid: &str,
) -> Result<()> {
    let id = text(event, "sourceId");
    let title = match text(event, "title") {
        "" => "Event available",
        t => t,
    };
    let kind = "event-watchlist-available";
    outbox
        .enqueue(&NotificationIntent {
            r#type: kind.into(),
            entity_type: "event".into(),
            entity_id: id.into(),
            recipient_scope: "event-watchers".into(),
            recipient_user_ids: vec![uid.into()],
            title: title.into(),
            body: "A new spot is available. Open the event to book it.".into(),
            click_url: "/game".into(),
            icon_url: text(event, "imageUrl").into(),
            tag: format!("{kind}-{id}-{uid}"),
            created_user: RULE.into(),
            payload: [
                ("eventId", id),
                ("eventTitle", title),
                ("eventScope", "watchlist"),
                (
                    "notification_title_key",
                    "notification.event.watchlist.available.title",
                ),
                (
                    "notification_message_key",
                    "notification.event.watchlist.available.message",
                ),
                ("notification_tone", "success"),
                ("notification_avatar_icon", "visibility"),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect(),
            ..Default::default()
        })
        .await
        .map_err(|e| Error::custom(e.to_string()))?;
    Ok(())
}
