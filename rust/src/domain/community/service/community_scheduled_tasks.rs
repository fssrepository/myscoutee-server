use super::{
    community_access::member_groups,
    community_case_counter_work::{Audience, TASKS, save_record, text, version},
    community_case_items::{community_names, fields},
    community_case_save::{SaveCase, valid_fields},
    community_cases::{Query, case_page},
};
use crate::domain::groups::api::base_groups::BASE_IDS;
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
    options::FindOptions,
};
use myscoutee_base::{
    common::{iso, mongo_id, parse_exact_instant},
    domain::accounts::{count, profile_strings},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use time::OffsetDateTime;
use uuid::Uuid;
const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;
const BAD: StatusCode = StatusCode::BAD_REQUEST;
const DENIED: StatusCode = StatusCode::FORBIDDEN;
const CONFLICT: StatusCode = StatusCode::CONFLICT;
const GROUP: &str = BASE_IDS[1];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveTask {
    #[serde(flatten)]
    fields: SaveCase,
    start_at_iso: String,
    frequency: String,
}

pub(super) fn task_date(now: OffsetDateTime) -> String {
    let now = now.to_offset(time::UtcOffset::UTC);
    format!(
        "{}T{:02}:{:02}:{:02}.{:03}Z",
        now.date(),
        now.hour(),
        now.minute(),
        now.second(),
        now.millisecond()
    )
}

pub async fn page(db: &Database, actor: &str, q: Query) -> Result<Value, StatusCode> {
    let status = q
        .status
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or("active");
    if !matches!(status, "active" | "paused" | "trash") {
        return Err(BAD);
    }
    let (page, limit) = case_page(q.cursor.as_deref(), q.page_size.as_deref())?;
    let managed = member_groups(db, actor, true).await.map_err(|_| STORAGE)?;
    let joined = member_groups(db, actor, false).await.map_err(|_| STORAGE)?;
    let mut filter = doc! {"baseGroupId":GROUP,"$or":[
     {"communityId":null,"ownerAccountId":actor},
     {"communityId":{"$in":&managed}},
     {"communityId":{"$in":joined},"$or":[{"audienceAll":true},{"audienceAccountIds":actor}]}
    ]};
    if status == "trash" {
        filter.insert("deleted", true);
    } else {
        filter.insert("deleted", doc! {"$ne":true});
        filter.insert("enabled", status == "active");
    }
    let mut opts = FindOptions::default();
    opts.sort = Some(task_order());
    opts.limit = Some(limit);
    if page > 0 {
        opts.skip = Some((page * limit) as u64);
    }
    let rows: Vec<Document> = db
        .collection::<Document>(TASKS)
        .find(filter)
        .with_options(opts)
        .await
        .map_err(|_| STORAGE)?
        .try_collect()
        .await
        .map_err(|_| STORAGE)?;
    let items = task_items(db, actor, &rows, &managed)
        .await
        .map_err(|_| STORAGE)?;
    let user = db
        .collection::<Document>("users")
        .find_one(doc! {"userId":actor})
        .projection(doc! {"menuCounters":1})
        .await
        .map_err(|_| STORAGE)?
        .unwrap_or_default();
    let empty = Document::new();
    let menu = user.get_document("menuCounters").unwrap_or(&empty);
    let mut counters = HashMap::new();
    for key in ["active", "paused", "trash"] {
        counters.insert(key, count(menu, &format!("communityTask_{key}")));
    }
    counters.insert("total", counters["active"] + counters["paused"]);
    let total = counters[status];
    let next = ((page + 1) * limit < total).then(|| (page + 1).to_string());
    Ok(json!({"items":items,"context":counters,"total":total,"nextCursor":next}))
}

async fn task_items(
    db: &Database,
    actor: &str,
    rows: &[Document],
    managed: &[String],
) -> mongodb::error::Result<Vec<Value>> {
    let ids: HashSet<String> = rows
        .iter()
        .filter_map(|row| row.get_str("communityId").ok().map(str::to_owned))
        .collect();
    let names = community_names(db, ids.clone()).await?;
    let mut members = HashMap::<String, HashSet<String>>::new();
    if !ids.is_empty() {
        let mut accepted=db.collection::<Document>("activityMembers").find(doc!{"ownerType":"community","ownerId":{"$in":ids.into_iter().collect::<Vec<_>>()},"status":"accepted"}).projection(doc!{"userId":1,"ownerId":1}).await?;
        while let Some(m) = accepted.try_next().await? {
            members
                .entry(text(&m, "ownerId").into())
                .or_default()
                .insert(text(&m, "userId").to_owned());
        }
    }
    let empty = HashSet::new();
    Ok(rows
        .iter()
        .map(|row| {
            let group = text(row, "communityId");
            if group.is_empty() {
                let owner = text(row, "ownerAccountId");
                item(row, "", &HashSet::from([owner.to_owned()]), actor == owner)
            } else {
                item(
                    row,
                    names.get(group).map(String::as_str).unwrap_or_default(),
                    members.get(group).unwrap_or(&empty),
                    managed.iter().any(|id| id == group),
                )
            }
        })
        .collect())
}
fn item(row: &Document, name: &str, accepted: &HashSet<String>, manage: bool) -> Value {
    let mut item = fields(
        row,
        "id communityId title description caseType audienceAll audienceAccountIds startAtIso nextDueAtIso frequency enabled createdAtIso updatedAtIso version",
    );
    let affected = if row.get_bool("audienceAll") == Ok(true) {
        accepted.len()
    } else {
        profile_strings(row, "audienceAccountIds")
            .into_iter()
            .filter(|id| accepted.contains(id))
            .collect::<HashSet<_>>()
            .len()
    };
    let status = if row.get_bool("deleted") == Ok(true) {
        "trash"
    } else if row.get_bool("enabled") == Ok(true) {
        "active"
    } else {
        "paused"
    };
    item["affectedCount"] = json!(affected);
    item["communityName"] = json!(name);
    item["canManage"] = json!(manage);
    item["status"] = json!(status);
    item
}
async fn managed_task(
    db: &Database,
    actor: &str,
    id: Option<&str>,
    group: &str,
) -> Result<(Option<Document>, Audience), StatusCode> {
    let old = if let Some(id) = id {
        let row = db
            .collection::<Document>(TASKS)
            .find_one(doc! {"_id":mongo_id::value(id),"baseGroupId":GROUP})
            .await
            .map_err(|_| STORAGE)?
            .ok_or(StatusCode::NOT_FOUND)?;
        if text(&row, "communityId").is_empty() && text(&row, "ownerAccountId") != actor {
            return Err(DENIED);
        }
        Some(row)
    } else {
        None
    };
    let group = old
        .as_ref()
        .map(|v| text(v, "communityId"))
        .unwrap_or(group);
    let roster = Audience::load(db, group).await.map_err(|_| STORAGE)?;
    if !group.is_empty() {
        if !roster.active || BASE_IDS.contains(&group) {
            return Err(StatusCode::NOT_FOUND);
        }
        if !roster.admins.iter().any(|id| id == actor) {
            return Err(DENIED);
        }
    }
    Ok((old, roster))
}
pub async fn save(db: &Database, actor: &str, req: SaveTask) -> Result<Value, StatusCode> {
    let q = req.fields;
    let start = task_date(parse_exact_instant(&req.start_at_iso).ok_or(BAD)?);
    if !valid_fields(&q.title, &q.description, &q.case_type)
        || !matches!(
            req.frequency.as_str(),
            "once" | "monthly" | "quarterly" | "yearly"
        )
    {
        return Err(BAD);
    }
    let group = q
        .community_id
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_default();
    let (old, roster) = managed_task(db, actor, q.id.as_deref(), group).await?;
    if old
        .as_ref()
        .is_some_and(|v| v.get_bool("deleted") == Ok(true) || version(v) != q.version)
    {
        return Err(CONFLICT);
    }
    let all = !roster.id.is_empty() && q.audience_all;
    let audience = if roster.id.is_empty() {
        vec![actor.to_owned()]
    } else {
        let selected = roster.select(all, q.audience_account_ids)?;
        if selected.is_empty() {
            return Err(BAD);
        }
        if all { Vec::new() } else { selected }
    };
    let now = iso(OffsetDateTime::now_utc());
    let mut row=old.clone().unwrap_or_else(||{
 let mut v=doc!{"_id":Uuid::new_v4().to_string(),"baseGroupId":GROUP,"ownerAccountId":actor,"createdAtIso":&now,"enabled":true};
 if !roster.id.is_empty(){v.insert("communityId",&roster.id);}
 v
 });
    if text(&row, "startAtIso") != start || text(&row, "frequency") != req.frequency {
        row.insert("nextDueAtIso", &start);
    }
    row.insert("startAtIso", start);
    row.insert("frequency", req.frequency);
    row.insert("title", q.title.trim());
    row.insert("description", q.description.trim());
    row.insert("caseType", q.case_type);
    row.insert("audienceAll", all);
    row.insert("audienceAccountIds", audience);
    row.insert("updatedAtIso", now);
    row.insert("deleted", false);
    persist(db, actor, row, old.as_ref(), roster).await
}
pub async fn action(
    db: &Database,
    actor: &str,
    id: &str,
    action: &str,
) -> Result<Value, StatusCode> {
    let (old, roster) = managed_task(db, actor, Some(id), "").await?;
    let old = old.ok_or(StatusCode::NOT_FOUND)?;
    let allowed = if old.get_bool("deleted") == Ok(true) {
        action == "restore"
    } else {
        action == "trash"
            || action
                == if old.get_bool("enabled") == Ok(true) {
                    "pause"
                } else {
                    "resume"
                }
    };
    if !allowed {
        return Err(CONFLICT);
    }
    let mut row = old.clone();
    row.insert("deleted", action == "trash");
    row.insert("enabled", matches!(action, "resume" | "restore"));
    row.insert("updatedAtIso", iso(OffsetDateTime::now_utc()));
    persist(db, actor, row, Some(&old), roster).await
}
async fn persist(
    db: &Database,
    actor: &str,
    row: Document,
    old: Option<&Document>,
    roster: Audience,
) -> Result<Value, StatusCode> {
    let saved = save_record(db, TASKS, row, old, &roster).await?;
    let accepted = if roster.id.is_empty() {
        HashSet::from([actor.to_owned()])
    } else {
        roster
            .accepted
            .iter()
            .map(|m| text(m, "userId").to_owned())
            .collect()
    };
    Ok(item(&saved, &roster.name, &accepted, true))
}

use super::{
    community_access::document_id,
    community_case_counter_work::{CASES, finish_changes},
    community_case_save::Change,
};
use mongodb::error::{Error, Result as DbResult};
pub(super) const LEAD: time::Duration = time::Duration::days(45);
pub(super) fn schedule_filter(due: Document) -> Document {
    doc! {"baseGroupId":GROUP,"enabled":true,"deleted":{"$ne":true},"nextDueAtIso":due}
}
pub(super) fn task_order() -> Document {
    doc! {"nextDueAtIso":1,"_id":1}
}
fn next_due(value: &str, frequency: &str) -> DbResult<Option<String>> {
    let months = match frequency {
        "monthly" => 1,
        "quarterly" => 3,
        "yearly" => 12,
        _ => return Ok(None),
    };
    let invalid = || Error::custom("invalid scheduled case date");
    let at = parse_exact_instant(value).ok_or_else(invalid)?;
    let offset = at.month() as u8 - 1 + months;
    let year = at.year() + i32::from(offset / 12);
    let month = time::Month::try_from(offset % 12 + 1).map_err(Error::custom)?;
    let day = at.day().min(time::util::days_in_month(month, year));
    let date = time::Date::from_calendar_date(year, month, day).map_err(Error::custom)?;
    Ok(Some(task_date(at.replace_date(date))))
}
pub async fn create_due<F>(
    db: &Database,
    now: OffsetDateTime,
    notify: impl Fn(Change) -> F,
) -> DbResult<i32>
where
    F: Future<Output = DbResult<()>>,
{
    let filter = schedule_filter(doc! {"$lte":task_date(now+LEAD)});
    let due: Vec<Document> = db
        .collection::<Document>(TASKS)
        .find(filter)
        .sort(task_order())
        .limit(100)
        .await?
        .try_collect()
        .await?;
    let mut rosters = HashMap::<String, Audience>::new();
    let mut created = 0;
    for task in due {
        let group = text(&task, "communityId");
        if !rosters.contains_key(group) {
            rosters.insert(group.to_owned(), Audience::load(db, group).await?);
        }
        let roster = &rosters[group];
        if !group.is_empty() && !roster.active {
            continue;
        }
        let Some(candidate) = occurrence(&task, roster, now) else {
            continue;
        };
        let (change, inserted) = ensure_occurrence(db, candidate, roster).await?;
        if inserted {
            created += 1
        }
        notify(change).await?;
        let next = next_due(text(&task, "nextDueAtIso"), text(&task, "frequency"))?;
        let mut update = task.clone();
        update.insert("updatedAtIso", iso(now));
        update.insert("deleted", false);
        update.insert("enabled", next.is_some());
        if let Some(next) = next {
            update.insert("nextDueAtIso", next);
        }
        match save_record(db, TASKS, update, Some(&task), roster).await {
            Ok(_) | Err(StatusCode::CONFLICT) => {}
            Err(_) => return Err(Error::custom("cannot advance scheduled case")),
        }
    }
    Ok(created)
}
fn occurrence(task: &Document, roster: &Audience, now: OffsetDateTime) -> Option<Document> {
    let personal = roster.id.is_empty();
    let mut accepted = HashSet::new();
    let mut ids = Vec::new();
    if personal {
        accepted.insert(text(task, "ownerAccountId"));
    } else {
        for m in &roster.accepted {
            let id = text(m, "userId");
            if accepted.insert(id) {
                ids.push(id.to_owned());
            }
        }
    }
    if task.get_bool("audienceAll") != Ok(true) {
        ids = profile_strings(task, "audienceAccountIds")
            .into_iter()
            .filter(|id| accepted.contains(id.as_str()))
            .collect();
    }
    if ids.is_empty() {
        return None;
    }
    let mut participants = ids.clone();
    for admin in &roster.admins {
        if !participants.contains(admin) {
            participants.push(admin.clone())
        }
    }
    let mut states = Document::new();
    for id in &participants {
        states.insert(id, if personal { "accepted" } else { "invited" });
    }
    let task_id = document_id(task);
    let due = text(task, "nextDueAtIso");
    let mut row = doc! {"_id":format!("scheduled-case:{task_id}:{due}"),"baseGroupId":GROUP,
    "status":"open","caseType":text(task,"caseType"),"title":text(task,"title"),"description":text(task,"description"),
    "audienceAll":task.get_bool("audienceAll").unwrap_or(false),"audienceAccountIds":ids,
    "participantAccountIds":&participants,"attentionAccountIds":&participants,"memberStates":states,
    "scheduledTaskId":task_id,"dueAtIso":due,"createdAtIso":iso(now),"updatedAtIso":iso(now),
    "support":[],"offers":[],"recommendations":[],"boardTasks":[],"chatAccountIds":[]};
    if personal {
        row.insert("ownerAccountId", text(task, "ownerAccountId"));
    } else {
        row.insert("communityId", &roster.id);
    }
    Some(row)
}
async fn ensure_occurrence(
    db: &Database,
    candidate: Document,
    roster: &Audience,
) -> DbResult<(Change, bool)> {
    let cases = db.collection::<Document>(CASES);
    let filter = doc! {"_id":text(&candidate,"_id")};
    let mut previous = cases.find_one(filter.clone()).await?;
    if previous.is_none() {
        match save_record(db, CASES, candidate, None, roster).await {
            Ok(record) => {
                return Ok((
                    Change {
                        record,
                        action: "reminder".into(),
                    },
                    true,
                ));
            }
            Err(StatusCode::CONFLICT) => previous = cases.find_one(filter).await?,
            Err(_) => return Err(Error::custom("cannot create scheduled case")),
        }
    }
    let record = previous.ok_or_else(|| Error::custom("missing scheduled occurrence"))?;
    finish_changes(db, CASES, &record, "counterState").await?;
    Ok((
        Change {
            record,
            action: "reminder".into(),
        },
        false,
    ))
}
