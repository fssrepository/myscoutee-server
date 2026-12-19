use super::{
    activities_members::text,
    activities_mingle::{ROUNDS, stored_tables},
    event_job_queries::event_owner_filter,
};
use crate::domain::affinity::service::meeting_evidence::record_meetings;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
    error::Result,
};
use myscoutee_base::common::distinct_ids;
use std::collections::{HashMap, HashSet};
pub(super) async fn project_completed_events(
    db: &Database,
    scope: &Document,
    now: &str,
    limit: i64,
) -> Result<usize> {
    let mut projected = project_completed_rounds(db, scope, now, limit).await?;
    let events = db.collection::<Document>("events");
    let due = doc! {"workspaceGroupId":scope,"mode":{"$ne":"Mingle"},"friendshipsProjected":{"$ne":true},"published":{"$ne":false},"status":"A","sourceId":{"$exists":true,"$nin":["",Bson::Null]},"endAtIso":{"$exists":true,"$nin":["",Bson::Null],"$lte":now}};
    let mut rows: Vec<Document> = events
        .find(due)
        .sort(doc! {"endAtIso":1,"sourceId":1})
        .limit(limit)
        .projection(doc! {"sourceId":1,"title":1,"endAtIso":1})
        .await?
        .try_collect()
        .await?;
    let mut seen = HashSet::new();
    rows.retain(|r| !text(r, "sourceId").is_empty() && seen.insert(text(r, "sourceId").to_owned()));
    if rows.is_empty() {
        return Ok(projected);
    }
    let ids = distinct_ids(rows.iter().map(|r| text(r, "sourceId")));
    let mut members=db.collection::<Document>("activityMembers").find(doc!{"ownerType":"event","ownerId":{"$in":ids},"status":"accepted","organizerOnly":{"$ne":true}}).projection(doc!{"ownerId":1,"userId":1}).await?;
    let mut participants = HashMap::<String, Vec<String>>::new();
    while let Some(m) = members.try_next().await? {
        participants
            .entry(text(&m, "ownerId").into())
            .or_default()
            .push(text(&m, "userId").to_owned());
    }
    for event in rows {
        let id = text(&event, "sourceId");
        let end = text(&event, "endAtIso");
        record_meetings(
            db,
            id,
            text(&event, "title"),
            end,
            &[participants.remove(id).unwrap_or_default()],
        )
        .await?;
        // Only acknowledge the exact occurrence after all of its meeting writes are durable.
        events
            .update_many(
                doc! {"sourceId":id,"endAtIso":end,"workspaceGroupId":scope},
                doc! {"$set":{"friendshipsProjected":true}},
            )
            .await?;
        projected += 1;
    }
    Ok(projected)
}
async fn project_completed_rounds(
    db: &Database,
    scope: &Document,
    now: &str,
    limit: i64,
) -> Result<usize> {
    let mut pipeline = vec![
        doc! {"$match":{"status":"COMPLETED","meetingsProjected":{"$ne":true},"completedAtIso":{"$lte":now}}},
    ];
    pipeline.extend(event_owner_filter("eventId", scope));
    pipeline.extend([
        doc! {"$sort":{"completedAtIso":1,"eventId":1,"roundNumber":1}},
        doc! {"$limit":limit},
    ]);
    let rounds = db.collection::<Document>(ROUNDS);
    let rows: Vec<Document> = rounds.aggregate(pipeline).await?.try_collect().await?;
    if rows.is_empty() {
        return Ok(0);
    }
    let ids = distinct_ids(rows.iter().map(|r| text(r, "eventId")));
    let mut events = db
        .collection::<Document>("events")
        .find(doc! {"mode":"Mingle","workspaceGroupId":scope,"sourceId":{"$in":ids}})
        .projection(doc! {"sourceId":1,"title":1})
        .await?;
    let mut titles = HashMap::<String, String>::new();
    while let Some(e) = events.try_next().await? {
        titles
            .entry(text(&e, "sourceId").into())
            .or_insert_with(|| text(&e, "title").into());
    }
    let mut count = 0;
    for round in rows {
        let id = text(&round, "eventId");
        let Some(title) = titles.get(id) else {
            continue;
        };
        let stamp = text(&round, "completedAtIso");
        let groups: Vec<_> = stored_tables(&round)
            .into_iter()
            .map(|t| t.member_user_ids)
            .collect();
        record_meetings(db, id, title, stamp, &groups).await?;
        rounds
            .update_one(
                doc! {"_id":round.get("_id"),"completedAtIso":stamp},
                doc! {"$set":{"meetingsProjected":true}},
            )
            .await?;
        count += 1;
    }
    Ok(count)
}
