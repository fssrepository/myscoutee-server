use super::{
    community_access::document_id,
    community_announcements::close,
    community_case_counter_work::{ANNOUNCEMENTS, Audience, text},
    community_scheduled_tasks::task_date,
};
use crate::domain::groups::api::base_groups::BASE_IDS;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
    error::{Error, Result},
};
use myscoutee_base::{
    common::{
        changes::{Changes, Subscription},
        mongo_id, parse_exact_instant,
    },
    domain::{
        accounts::AccountLogin,
        notifications::{
            NotificationDelivery,
            service::notification_rule_registry::{JobAdmission, NotificationRuleRegistry},
        },
    },
};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};
use time::OffsetDateTime;
use tokio::time::Instant;

const RULE: &str = "community-voting-close";
pub fn watch(stream: &Changes, registry: Arc<NotificationRuleRegistry>, login: Arc<AccountLogin>) {
    stream.watch(Subscription {
        name: "community-voting",
        collections: vec![ANNOUNCEMENTS],
        fields: vec![
            "status",
            "voting",
            "deadlineIso",
            "closedAtIso",
            "closureNotifiedAtIso",
        ],
        before_wakeup: None,
        disconnect: None,
        run: Arc::new(move || {
            let registry = registry.clone();
            let login = login.clone();
            Box::pin(async move {
                let mut outbox = login.roles(registry.demo).outbox;
                outbox.group = Some(BASE_IDS[1]);
                if next_closure(&registry.db).await?.is_none() {
                    return Ok(None);
                }
                for job in registry.configured_groups(RULE).await? {
                    if job.group.as_deref() != Some(BASE_IDS[1]) {
                        continue;
                    }
                    let now = OffsetDateTime::now_utc();
                    let Some(run) = job
                        .begin(
                            JobAdmission::Scheduled,
                            "Closing community votes.",
                            RULE,
                            now,
                        )
                        .await?
                    else {
                        continue;
                    };
                    match close_due(&registry.db, now, &outbox).await {
                        Ok(n) => {
                            run.finish(n, "completed", "Community votes processed.")
                                .await?;
                        }
                        Err(e) => {
                            run.finish(0, "failed", "Unable to close community votes.")
                                .await?;
                            return Err(e);
                        }
                    }
                }
                next_closure(&registry.db).await
            })
        }),
    })
}
fn vote_filter() -> Document {
    doc! {"status":"published","voting":true,"closureNotifiedAtIso":null}
}
async fn next_closure(db: &Database) -> Result<Option<Instant>> {
    let due = doc! {"$cond":[{"$ne":[{"$ifNull":["$closedAtIso",null]},null]},"1970-01-01T00:00:00Z","$deadlineIso"]};
    let pipeline = [
        doc! {"$match":vote_filter()},
        doc! {"$project":{"_id":0,"due":due}},
        doc! {"$sort":{"due":1}},
        doc! {"$limit":1},
    ];
    let Some(row) = db
        .collection::<Document>(ANNOUNCEMENTS)
        .aggregate(pipeline)
        .await?
        .try_next()
        .await?
    else {
        return Ok(None);
    };
    let at = parse_exact_instant(text(&row, "due"))
        .ok_or_else(|| Error::custom("invalid vote deadline"))?;
    let delay = (at - OffsetDateTime::now_utc())
        .try_into()
        .unwrap_or(Duration::ZERO);
    Ok(Some(Instant::now() + delay.max(Duration::from_secs(60))))
}
pub async fn close_due(
    db: &Database,
    now: OffsetDateTime,
    outbox: &impl NotificationDelivery,
) -> Result<i32> {
    let cutoff = task_date(now);
    let mut filter = vote_filter();
    filter.insert(
        "$or",
        vec![
            doc! {"deadlineIso":{"$lte":&cutoff}},
            doc! {"closedAtIso":{"$ne":null}},
        ],
    );
    let mut cursor = db
        .collection::<Document>(ANNOUNCEMENTS)
        .find(filter)
        .sort(doc! {"_id":1})
        .batch_size(100)
        .await?;
    let mut due = Vec::new();
    // Apply the run limit after filtering inactive groups.
    while due.len() < 100 {
        let mut batch = Vec::new();
        while batch.len() < 100 {
            let Some(row) = cursor.try_next().await? else {
                break;
            };
            batch.push(row);
        }
        if batch.is_empty() {
            break;
        }
        let ids = batch
            .iter()
            .map(|r| mongo_id::value(text(r, "communityId")))
            .collect::<Vec<_>>();
        let filter = doc! {"_id":{"$in":ids,"$ne":BASE_IDS[1]},"groupType":"community","lifecycleStatus":{"$nin":["deleted","under-review"]}};
        let mut active = db
            .collection::<Document>("communityGroups")
            .find(filter)
            .projection(doc! {"_id":1})
            .await?;
        let mut eligible = HashSet::new();
        while let Some(group) = active.try_next().await? {
            eligible.insert(document_id(&group));
        }
        let done = batch.len() < 100;
        let remaining = 100 - due.len();
        due.extend(
            batch
                .into_iter()
                .filter(|r| eligible.contains(text(r, "communityId")))
                .take(remaining),
        );
        if done {
            break;
        }
    }
    let mut rosters = HashMap::new();
    let n = due.len() as i32;
    for row in due {
        let group = text(&row, "communityId").to_owned();
        if !rosters.contains_key(&group) {
            rosters.insert(group.clone(), Audience::load(db, &group).await?);
        }
        close(db, outbox, &rosters[&group], row, RULE, &cutoff)
            .await
            .map_err(Error::custom)?;
    }
    Ok(n)
}
