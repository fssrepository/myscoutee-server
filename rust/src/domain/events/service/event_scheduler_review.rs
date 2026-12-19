use super::{
    activities_members::text,
    event_ownership::stored_status,
    event_stage_action::{
        StageRuntimes, load_stage_runtimes, overlay_stage_status, save_stage_record,
    },
};
use crate::domain::events::{
    algorithm::tournament_group_count_policy::count_for_incoming,
    document::activity_event::{has_leaderboard, stage_status, tournament_current_stage},
    mapper::activity_event_sub_events::runtime_stages,
};
use chrono::NaiveDateTime;
use chrono_tz::Tz;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
    error::{Error, Result},
};
use myscoutee_base::{
    common::{distinct_ids, iso, parse_exact_instant, resolve_local_time, system_time_zone},
    domain::accounts::count,
};
use std::collections::HashSet;
use time::OffsetDateTime;

// The scheduler uses the computed group count, independently of the current-stage badge.
pub(super) fn scheduled_tournament_stage(stage: &Document) -> bool {
    let capacity = count(stage, "capacityMax") as i32;
    has_leaderboard(stage)
        || count_for_incoming(
            count(stage, "tournamentGroupCapacityMin") as i32,
            count(stage, "tournamentGroupCapacityMax") as i32,
            capacity,
            capacity,
        ) > 0
}

fn scheduled_stage_date(value: &str, zone: Tz) -> Option<OffsetDateTime> {
    if let Some(t) = parse_exact_instant(value) {
        return Some(t);
    }
    let wall = NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M:%S%.f")
        .or_else(|_| NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M"))
        .ok()?;
    let t = resolve_local_time(wall, zone, None)?;
    OffsetDateTime::from_unix_timestamp_nanos(
        i128::from(t.timestamp()) * 1_000_000_000 + i128::from(t.timestamp_subsec_nanos()),
    )
    .ok()
}

fn review_stage(
    stage: &mut Document,
    can_start: bool,
    closing: bool,
    now: OffsetDateTime,
    zone: Tz,
    stamp: &str,
) -> bool {
    if !scheduled_tournament_stage(stage) || stage_status(stage) != "A" {
        return false;
    }
    let (status, reason) = if closing {
        if scheduled_stage_date(text(stage, "endAt"), zone).is_none_or(|end| end > now) {
            return false;
        }
        ("SR", "stage-ended")
    } else {
        if !can_start
            || !text(stage, "stageStatusUpdatedAt").is_empty()
            || !text(stage, "stageFinalizedAt").is_empty()
            || scheduled_stage_date(text(stage, "startAt"), zone).is_none_or(|start| start <= now)
        {
            return false;
        }
        ("RS", "awaiting-tournament-start")
    };
    stage.extend(doc!{"stageStatus":status,"stageStatusReason":reason,"stageStatusUpdatedAt":stamp,"stageFinalizedAt":null,"stageFinalizedByUserId":null});
    true
}

async fn review_stage_pass(
    db: &Database,
    rows: &mut [Document],
    states: Option<&StageRuntimes>,
    now: OffsetDateTime,
    zone: Tz,
) -> Result<usize> {
    let mut changed = HashSet::new();
    let stamp = iso(now);
    for event in rows {
        let id = text(event, "sourceId");
        if id.is_empty() || stored_status(event) != "A" {
            continue;
        }
        let mut stages = runtime_stages(event)?;
        if let Some(states) = states {
            overlay_stage_status(states, id, &mut stages);
        }
        let mut write = false;
        let mut can_start = true;
        for item in &mut stages {
            let allowed = can_start;
            can_start = item.as_document().is_some_and(|s| stage_status(s) == "F");
            let Some(stage) = item.as_document_mut() else {
                continue;
            };
            if !review_stage(stage, allowed, states.is_some(), now, zone, &stamp) {
                continue;
            }
            let sub = text(stage, "id");
            if changed.insert((id.to_owned(), sub.to_owned()))
                && let Some(runtime) = states.and_then(|m| m.get(id)).and_then(|m| m.get(sub))
            {
                let patch = doc! {"stageStatus":text(stage,"stageStatus"),"stageStatusReason":text(stage,"stageStatusReason"),"stageStatusUpdatedAt":&stamp,"updatedDate":&stamp,"updatedUser":"scheduler"};
                save_stage_record(
                    &db.collection("activitySubEventStageRuntime"),
                    runtime,
                    patch,
                )
                .await
                .map_err(Error::custom)?;
            }
            write = true;
        }
        if !write || states.is_some() && !event.get_array("subEvents").is_ok_and(|v| !v.is_empty())
        {
            continue;
        }
        let version = super::event_lifecycle_work::next_event_version(event);
        let patch = doc! {"subEvents":stages.clone(),"currentStage":tournament_current_stage(&stages),"updatedDate":&stamp,"updatedUser":"scheduler","version":version};
        let result = db
            .collection::<Document>("events")
            .update_one(
                doc! {"_id":event.get("_id"),"version":event.get("version")},
                doc! {"$set":patch},
            )
            .await?;
        if result.matched_count == 0 {
            return Err(Error::custom("tournament changed during stage review"));
        }
        event.insert("version", version);
        event.insert("subEvents", stages);
    }
    Ok(changed.len())
}

pub async fn review_tournament_stages(
    db: &Database,
    scope: &Document,
    now: OffsetDateTime,
) -> Result<usize> {
    let filter = doc! {"workspaceGroupId":scope,"$or":[{"subEvents.0":{"$exists":true}},{"subEventDefinitions.0":{"$exists":true}}]};
    let fields = doc! {"sourceId":1,"version":1,"status":1,"startAtIso":1,"capacityMax":1,"subEvents":1,"subEventsEnabled":1,"subEventDefinitions":1};
    let mut rows: Vec<Document> = db
        .collection("events")
        .find(filter)
        .projection(fields)
        .await?
        .try_collect()
        .await?;
    let zone = system_time_zone();
    let starts = review_stage_pass(db, &mut rows, None, now, zone).await?;
    let ids = distinct_ids(rows.iter().map(|e| text(e, "sourceId")));
    let states = load_stage_runtimes(db, &ids).await?;
    let closed = review_stage_pass(db, &mut rows, Some(&states), now, zone).await?;
    Ok(starts + closed)
}
