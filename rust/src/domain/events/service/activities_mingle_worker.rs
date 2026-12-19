use super::{
    activities_members::text,
    activities_mingle::{MingleError, SESSIONS, change_mingle, mingle_event},
    event_job_queries::event_owned,
    event_member_invites::event_join_lock,
    event_scheduler::run_scheduled_groups,
};
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
    error::Result,
};
use myscoutee_base::{
    common::{
        changes::{Changes, Subscription},
        iso, parse_instant,
    },
    domain::{
        accounts::{AccountLogin, count},
        notifications::{Outbox, service::notification_rule_registry::NotificationRuleRegistry},
    },
};
use std::{sync::Arc, time::Duration};
use time::OffsetDateTime;
use tokio::time::Instant;

pub fn watch(stream: &Changes, registry: Arc<NotificationRuleRegistry>, login: Arc<AccountLogin>) {
    stream.watch(Subscription {
        name: "mingle-phase",
        collections: vec![SESSIONS],
        fields: vec!["status", "phaseEndsAtIso"],
        before_wakeup: None,
        disconnect: None,
        run: Arc::new(move || {
            let registry = registry.clone();
            let login = login.clone();
            Box::pin(async move { run(&registry, login.roles(registry.demo).outbox).await })
        }),
    });
}

fn timed(end: Document) -> Document {
    doc! {"status":{"$in":["ROUND","BREAK"]},"phaseEndsAtIso":end}
}

async fn deadline(db: &Database) -> Result<Option<OffsetDateTime>> {
    let row = db
        .collection::<Document>(SESSIONS)
        .find_one(timed(doc! {"$ne":null}))
        .projection(doc! {"phaseEndsAtIso":1})
        .sort(doc! {"phaseEndsAtIso":1})
        .await?;
    Ok(row.and_then(|r| parse_instant(text(&r, "phaseEndsAtIso"))))
}

pub async fn run(
    registry: &Arc<NotificationRuleRegistry>,
    outbox: Outbox<'_>,
) -> Result<Option<Instant>> {
    let mut next = deadline(&registry.db).await?;
    if next.is_some_and(|end| end <= OffsetDateTime::now_utc()) {
        run_scheduled_groups(
            registry,
            outbox,
            "event-mingle-advance",
            "Unable to advance Mingle sessions.",
            advance_group,
        )
        .await?;
        next = deadline(&registry.db).await?;
    }
    Ok(next.map(|date| {
        let delay = Duration::try_from(date - OffsetDateTime::now_utc()).unwrap_or_default();
        Instant::now() + delay.max(Duration::from_secs(5))
    }))
}

async fn advance_group(outbox: &Outbox<'_>) -> Result<()> {
    let db = outbox.db;
    let now = OffsetDateTime::now_utc();
    let mut pipeline = vec![
        doc! {"$match":timed(doc!{"$lte":iso(now)})},
        doc! {"$sort":{"phaseEndsAtIso":1}},
    ];
    pipeline.extend(event_owned(db, outbox.group, "eventId").await?);
    pipeline.extend([
        doc! {"$limit":50},
        doc! {"$project":{"eventId":1,"revision":1}},
    ]);
    let mut sessions = db
        .collection::<Document>(SESSIONS)
        .aggregate(pipeline)
        .await?;
    while let Some(session) = sessions.try_next().await? {
        let id = text(&session, "eventId");
        let rev = count(&session, "revision") as i32;
        if let Err(e) = advance(outbox, id, rev, now).await {
            if e.code != "MINGLE_STATE_CHANGED" {
                eprintln!("Unable to advance Mingle session {id:?} ({})", e.code)
            }
        }
    }
    Ok(())
}

async fn advance(
    outbox: &Outbox<'_>,
    id: &str,
    revision: i32,
    now: OffsetDateTime,
) -> std::result::Result<(), MingleError> {
    let _guard = event_join_lock(id).lock().await;
    let event = mingle_event(outbox.db, id).await?;
    change_mingle(
        outbox.db,
        outbox,
        event.as_ref(),
        id,
        "system",
        "advance",
        Some(revision),
        now,
        true,
    )
    .await?;
    Ok(())
}
