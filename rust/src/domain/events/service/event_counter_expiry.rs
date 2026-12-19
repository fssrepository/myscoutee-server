use super::{
    activities_members::{status, text},
    event_friendship_projection::project_completed_events,
    event_job_queries::event_workspace_criteria,
    event_ownership::stored_status,
};
use crate::domain::{
    accounts::service::organizer_following::refresh_for_viewers,
    feedback::service::feedback_eligibility::project_feedback_eligibility,
};
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
    error::{Error, Result},
    options::{UpdateOneModel, WriteModel},
};
use myscoutee_base::{
    common::{distinct_ids, first_non_blank, iso, redis::Client},
    domain::{
        accounts::{count, profile_strings},
        administration::{AdminTelemetryEvent, service::admin_telemetry},
        notifications::Outbox,
    },
};
use std::collections::{HashMap, HashSet};
use time::{Duration, OffsetDateTime};
const RULE: &str = "event-counter-expiry";
#[derive(Default)]
pub struct ExpiryResult {
    pub due: usize,
    pub affected: usize,
    pub updated: usize,
    pub feedback_sources: usize,
    pub feedback_users: usize,
    pub meetings: usize,
    pub events: u64,
    pub tickets: u64,
}
pub(super) async fn run(outbox: &Outbox<'_>, client: &Client) -> Result<(usize, String)> {
    let scope = event_workspace_criteria(outbox.db, outbox.group).await?;
    let r = expire_counters(outbox.db, &scope, OffsetDateTime::now_utc()).await?;
    let total = r.due + r.feedback_sources + r.meetings;
    let detail = if total > 0 || r.tickets > 0 {
        format!(
            "Expired {} event source(s), refreshed {}/{} affected user counter document(s), marked {} event record(s) and {} ticket record(s). Projected feedback counters for {} user(s) across {} event source(s) and friendships for {} event source(s).",
            r.due,
            r.updated,
            r.affected,
            r.events,
            r.tickets,
            r.feedback_users,
            r.feedback_sources,
            r.meetings
        )
    } else {
        "No expired event counters, ticket records, feedback counters, or friendships were due."
            .into()
    };
    if r.due > 0 {
        admin_telemetry::record(
            client,
            outbox.demo,
            None,
            AdminTelemetryEvent {
                event_key: "event.counter.expired".into(),
                domain: "jobs".into(),
                entity_id: RULE.into(),
                actor_user_id: RULE.into(),
                amount: Some(r.due as i64),
                ..Default::default()
            },
        )
        .await;
    }
    Ok((total, detail))
}
fn boundary(stamp: &str) -> Vec<Document> {
    vec![
        doc! {"endAtIso":{"$lte":stamp}},
        doc! {"endAtIso":{"$in":[Bson::Null,""]},"startAtIso":{"$lte":stamp}},
    ]
}
async fn due(
    db: &Database,
    scope: &Document,
    mut filter: Document,
    order: Document,
    batch: i64,
) -> Result<Vec<Document>> {
    filter
        .extend(doc! {"workspaceGroupId":scope,"sourceId":{"$exists":true,"$nin":["",Bson::Null]}});
    db.collection::<Document>("events")
        .find(filter)
        .sort(order)
        .limit(batch)
        .projection(doc! {"sourceId":1})
        .await?
        .try_collect()
        .await
}
async fn mark(db: &Database, scope: &Document, mut filter: Document, stamp: &str) -> Result<u64> {
    filter.extend(doc! {"workspaceGroupId":scope,"expired":{"$ne":true},"$or":boundary(stamp)});
    Ok(db
        .collection::<Document>("events")
        .update_many(
            filter,
            doc! {"$set":{"expired":true,"updatedDate":stamp,"updatedUser":RULE}},
        )
        .await?
        .modified_count)
}
pub async fn expire_counters(
    db: &Database,
    scope: &Document,
    now: OffsetDateTime,
) -> Result<ExpiryResult> {
    let mut r = ExpiryResult::default();
    let batch = std::env::var("EVENTS_COUNTER_EXPIRY_BATCH_SIZE")
        .ok()
        .and_then(|v| v.parse::<i32>().ok())
        .unwrap_or(200)
        .clamp(1, 1000) as i64;
    let stamp = iso(now);
    let mut followers=db.collection::<Document>("users").find(doc!{"workspaceGroupId":scope,"following.nextExpiryAtIso":{"$ne":Bson::Null,"$lte":&stamp}}).projection(doc!{"userId":1}).limit(200).await?;
    let mut viewers = vec![];
    while let Some(u) = followers.try_next().await? {
        viewers.push(text(&u, "userId").to_owned());
    }
    refresh_for_viewers(db, &viewers)
        .await
        .map_err(|e| Error::custom(e.to_string()))?;
    r.meetings = project_completed_events(db, scope, &stamp, batch).await?;
    let rows = due(
        db,
        scope,
        doc! {"expired":{"$ne":true},"status":"A","$or":boundary(&stamp)},
        doc! {"endAtIso":1,"startAtIso":1,"sourceId":1},
        batch,
    )
    .await?;
    let ids = distinct_ids(rows.iter().map(|r| text(r, "sourceId")));
    r.due = ids.len();
    let tickets = due(
        db,
        scope,
        doc! {"expired":{"$ne":true},"ticketing":true,"status":{"$ne":"T"},"$or":boundary(&stamp)},
        doc! {"endAtIso":1,"startAtIso":1,"_id":1},
        batch,
    )
    .await?;
    let feedback=due(db,scope,doc!{"feedbackCountersProjected":{"$ne":true},"generated":{"$ne":true},"status":{"$ne":"T"},"endAtIso":{"$lte":iso(now-Duration::hours(2))}},doc!{"endAtIso":1,"sourceId":1},batch).await?;
    let feedback_ids = distinct_ids(feedback.iter().map(|r| text(r, "sourceId")));
    r.feedback_sources = feedback_ids.len();
    r.feedback_users = project_feedback_eligibility(db, &feedback_ids, now).await?;
    if !tickets.is_empty() {
        let keys = tickets
            .iter()
            .filter_map(|r| r.get("_id"))
            .collect::<Vec<_>>();
        r.tickets = mark(
            db,
            scope,
            doc! {"_id":{"$in":keys},"ticketing":true,"status":{"$ne":"T"}},
            &stamp,
        )
        .await?;
    }
    if r.due > 0 {
        (r.affected, r.updated) = refresh_expired(db, &ids, &stamp).await?;
        r.events = mark(db, scope, doc! {"sourceId":{"$in":ids}}, &stamp).await?;
    }
    Ok(r)
}
#[derive(Default)]
struct Counts {
    active: HashSet<String>,
    invited: HashSet<String>,
    hosting: HashSet<String>,
}
fn active(event: &Document, now: &str) -> bool {
    event.get_bool("expired") != Ok(true)
        && stored_status(event) == "A"
        && first_non_blank([text(event, "endAtIso"), text(event, "startAtIso")])
            .is_none_or(|end| end > now)
}
async fn refresh_expired(db: &Database, sources: &[String], stamp: &str) -> Result<(usize, usize)> {
    let events = db.collection::<Document>("events");
    let members = db.collection::<Document>("activityMembers");
    let mut rows = events
        .find(doc! {"sourceId":{"$in":sources}})
        .projection(doc! {"ownerUserId":1,"creatorUserId":1,"admins":1})
        .await?;
    let mut ids = Vec::new();
    while let Some(row) = rows.try_next().await? {
        ids.push(text(&row, "ownerUserId").to_owned());
        ids.push(text(&row, "creatorUserId").to_owned());
        ids.extend(profile_strings(&row, "admins"));
    }
    let mut affected = members
        .find(doc! {"ownerId":{"$in":sources},"ownerType":"event"})
        .projection(doc! {"userId":1})
        .await?;
    while let Some(row) = affected.try_next().await? {
        ids.push(text(&row, "userId").to_owned());
    }
    let users = distinct_ids(ids.iter().map(String::as_str));
    if users.is_empty() {
        return Ok((0, 0));
    }
    let mut counts: HashMap<_, _> = users
        .iter()
        .map(|id| (id.as_str(), Counts::default()))
        .collect();
    let fields = doc! {"sourceId":1,"ownerUserId":1,"creatorUserId":1,"admins":1,"status":1,"expired":1,"acceptedMembers":1,"endAtIso":1,"startAtIso":1};
    let mut direct = events
        .find(doc! {"ownerUserId":{"$in":&users}})
        .projection(fields.clone())
        .await?;
    while let Some(e) = direct.try_next().await? {
        let owner = text(&e, "ownerUserId");
        let id = text(&e, "sourceId");
        if id.is_empty() || !active(&e, stamp) {
            continue;
        }
        let Some(c) = counts.get_mut(owner) else {
            continue;
        };
        if owner == text(&e, "creatorUserId")
            || profile_strings(&e, "admins").iter().any(|a| a == owner)
        {
            c.hosting.insert(id.into());
        } else {
            c.active.insert(id.into());
        }
    }
    let memberships: Vec<Document> = members
        .find(doc! {"ownerType":"event","userId":{"$in":&users}})
        .projection(doc! {"userId":1,"ownerId":1,"status":1,"requestKind":1,"pendingSource":1})
        .await?
        .try_collect()
        .await?;
    let linked_ids = distinct_ids(memberships.iter().map(|m| text(m, "ownerId")));
    let mut linked = events
        .find(doc! {"sourceId":{"$in":linked_ids}})
        .projection(fields)
        .await?;
    let mut preferred = HashMap::<String, Document>::new();
    let rank = |e: &Document| (stored_status(e) == "A", count(e, "acceptedMembers").max(0));
    while let Some(e) = linked.try_next().await? {
        let id = text(&e, "sourceId");
        if preferred.get(id).is_none_or(|old| rank(&e) >= rank(old)) {
            preferred.insert(id.into(), e);
        }
    }
    for m in memberships {
        let id = text(&m, "ownerId");
        if !preferred.get(id).is_some_and(|e| active(e, stamp)) {
            continue;
        }
        let Some(c) = counts.get_mut(text(&m, "userId")) else {
            continue;
        };
        match status(&m) {
            "I" => {
                c.invited.insert(id.into());
            }
            "pending"
                if matches!(text(&m, "requestKind"), "invite" | "waitlist-invite")
                    || text(&m, "pendingSource") == "admin" =>
            {
                c.invited.insert(id.into());
            }
            "pending" | "accepted" => {
                c.active.insert(id.into());
            }
            _ => {}
        }
    }
    let mut writes: Vec<WriteModel> = vec![];
    let ns = db.collection::<Document>("users").namespace();
    let retained =
        |name: &str| doc! {"$max":[0,{"$ifNull":[format!("$activities.event.{name}"),0]}]};
    for (id, c) in counts {
        let (a, i, h) = (
            c.active.len() as i32,
            c.invited.len() as i32,
            c.hosting.len() as i32,
        );
        let all = doc! {"$add":[a+i+h,retained("pending"),retained("drafts")]};
        let update = doc! {"activities.invitations":i,"activities.events":a,"activities.hosting":h,"activities.event.active":a,"activities.event.invitations":i,"activities.event.hosting":h,"activities.event.all":all};
        writes.push(
            UpdateOneModel::builder()
                .namespace(ns.clone())
                .filter(doc! {"userId":id})
                .update(vec![doc! {"$set":update}])
                .build()
                .into(),
        );
    }
    let result = db.client().bulk_write(writes).ordered(false).await?;
    Ok((users.len(), result.modified_count as usize))
}
