use super::event_checkout_basket::{PURGE, change_tracked, text};
use crate::domain::{
    accounts::service::user_activity_counters::refresh_event_counters,
    affinity::service::affinity_recompute_task::event_members_changed,
    events::service::event_member_actions::{expire_pending_checkout, keep_basket},
    payments::repository::event_checkout_basket_items::{ITEMS, RESERVED, basket_filter},
};
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
    error::Result,
};
use myscoutee_base::{
    common::{
        changes::{Changes, Subscription},
        distinct_ids, iso,
    },
    domain::{
        accounts::{AccountLogin, service::account_job_scopes::matching_owners},
        notifications::{
            Routing,
            service::notification_rule_registry::{JobAdmission, NotificationRuleRegistry},
        },
    },
};
use std::{collections::HashSet, sync::Arc, time::Duration};
use time::OffsetDateTime;
use tokio::time::Instant;

pub fn watch(stream: &Changes, registry: Arc<NotificationRuleRegistry>, login: Arc<AccountLogin>) {
    watch_with(stream, registry, login, Memberships::Local)
}
#[derive(Clone)]
pub enum Memberships {
    Local,
    #[cfg(feature = "transport")]
    Remote(Arc<myscoutee_base::common::transport::Client>),
}
pub fn watch_with(
    stream: &Changes,
    registry: Arc<NotificationRuleRegistry>,
    login: Arc<AccountLogin>,
    memberships: Memberships,
) {
    stream.watch(Subscription {
        name: PURGE,
        collections: vec![ITEMS, "notificationRuleConfigs"],
        fields: vec![
            "expiresAtIso",
            "status",
            "resultState",
            "enabled",
            "timing",
            "scheduleSlots",
        ],
        before_wakeup: None,
        disconnect: None,
        run: Arc::new(move || {
            let registry = registry.clone();
            let login = login.clone();
            let memberships = memberships.clone();
            Box::pin(async move {
                run(
                    &registry,
                    login.roles(registry.demo).outbox.routing,
                    &memberships,
                )
                .await
            })
        }),
    });
}

fn expiring_basket_items() -> Document {
    let mut filter = basket_filter(Bson::Null, &RESERVED);
    filter.remove("sourceId");
    filter.insert(
        "status",
        doc! {"$in":["draft","confirmed","waiting","approval-pending","approved"]},
    );
    filter.insert("expiresAtIso", doc! {"$exists":true,"$nin":["",null]});
    filter
}

pub async fn run(
    registry: &Arc<NotificationRuleRegistry>,
    routing: Routing,
    memberships: &Memberships,
) -> Result<Option<Instant>> {
    if registry
        .db
        .collection::<Document>(ITEMS)
        .find_one(expiring_basket_items())
        .projection(doc! {"_id":1})
        .await?
        .is_none()
    {
        return Ok(None);
    }
    let mut failure = None;
    for job in registry.configured_groups(PURGE).await? {
        let now = OffsetDateTime::now_utc();
        let run = match job
            .begin(
                JobAdmission::Scheduled,
                "Scanning expired checkout basket drafts.",
                "checkout-basket-purge",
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
        let count = match purge_basket_items(
            &registry.db,
            routing,
            job.group.as_deref(),
            &iso(now),
            memberships,
            registry.demo,
        )
        .await
        {
            Ok(count) => count,
            Err(err) => {
                let _ = run
                    .finish(0, "failed", "Unable to expire checkout reservations.")
                    .await;
                failure = Some(err);
                continue;
            }
        };
        let detail = if count == 0 {
            "No expired checkout basket items were due.".to_owned()
        } else {
            format!("Marked {count} expired checkout basket item(s) as deleted.")
        };
        if let Err(err) = run.finish(count, "completed", &detail).await {
            failure = Some(err);
        }
    }
    if let Some(err) = failure {
        return Err(err);
    }
    Ok(Some(Instant::now() + Duration::from_secs(60)))
}

async fn purge_basket_items(
    db: &Database,
    routing: Routing,
    group: Option<&str>,
    now: &str,
    memberships: &Memberships,
    _demo: bool,
) -> Result<i32> {
    let mut filter = expiring_basket_items();
    filter.insert(
        "expiresAtIso",
        doc! {"$exists":true,"$nin":["",null],"$lte":now},
    );
    let rows: Vec<Document> = db
        .collection::<Document>(ITEMS)
        .find(filter.clone())
        .projection(doc! {"userId":1,"sourceId":1})
        .await?
        .try_collect()
        .await?;
    if rows.is_empty() {
        return Ok(0);
    }
    let owners = matching_owners(
        db,
        routing,
        group,
        distinct_ids(rows.iter().map(|r| text(r, "userId"))),
    )
    .await?;
    let mut ids = vec![];
    let mut seen = HashSet::new();
    for row in &rows {
        let uid = text(row, "userId");
        let id = text(row, "sourceId");
        if !owners.contains(uid) {
            continue;
        }
        if let Some(key) = row.get("_id") {
            ids.push(key.clone())
        }
        if seen.insert((uid, id)) {
            match memberships {
                Memberships::Local => {
                    expire(db, id, uid, now, keep_basket(db, id, uid, now)).await?
                }
                #[cfg(feature = "transport")]
                Memberships::Remote(client) => {
                    crate::domain::events::transport::checkout_memberships::send(
                        client,
                        _demo,
                        group,
                        Some((id, uid, now)),
                    )
                    .await?
                }
            }
        }
    }
    if ids.is_empty() {
        return Ok(0);
    }
    filter.insert("_id", doc! {"$in":ids});
    let fields = doc! {"resultState":"deleted","pendingCounterTracked":false,"reservationActive":false,"updatedAtIso":now};
    change_tracked(db, group, filter, fields, false).await
}

pub async fn expire(
    db: &Database,
    id: &str,
    uid: &str,
    now: &str,
    keep: impl Future<Output = Result<bool>>,
) -> Result<()> {
    if expire_pending_checkout(db, id, uid, now, keep).await? {
        refresh_event_counters(db, &[uid.to_owned()]).await?;
        event_members_changed(db, id, uid).await?;
    }
    Ok(())
}
