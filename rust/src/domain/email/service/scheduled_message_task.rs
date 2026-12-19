use super::scheduled_message_worker::{ACTOR, PREPARE, TASKS};
use crate::domain::platform::service::job_group_scope::job_group;
use mongodb::{
    Database,
    bson::{Document, doc},
};
use myscoutee_base::{common::iso, domain::notifications::service::adjust_pending_count};
use time::{Duration, OffsetDateTime};
use uuid::Uuid;
pub async fn touch_user_activity(db: &Database, u: &Document) -> mongodb::error::Result<()> {
    let id = u.get_str("userId").unwrap_or_default();
    if id.is_empty()
        || u.get_str("status") == Ok("D")
        || u.get_str("profileStatus") == Ok("deleted")
    {
        return Ok(());
    }
    let group = job_group(db, u).await?;
    let now = OffsetDateTime::now_utc();
    save_runnable(
        db,
        group,
        &format!("user-profile-inactive-30d:{id}"),
        "user.profile.inactivate-after-inactivity",
        Some(id),
        now + Duration::days(30),
        doc! {"inactiveDays":"30"},
    )
    .await
}
pub async fn schedule_case_feedback(
    db: &Database,
    group: &str,
    key: &str,
    snapshot: String,
) -> mongodb::error::Result<()> {
    save_runnable(
        db,
        Some(group),
        &format!("case-feedback:{key}"),
        PREPARE,
        None,
        OffsetDateTime::now_utc(),
        doc! {"closedCase":snapshot},
    )
    .await
}
async fn save_runnable(
    db: &Database,
    group: Option<&str>,
    key: &str,
    action: &str,
    user: Option<&str>,
    due: OffsetDateTime,
    payload: Document,
) -> mongodb::error::Result<()> {
    let at = iso(OffsetDateTime::now_utc());
    let set = doc! {"baseGroupId":group,"actionKey":action,"userId":user,"eventId":null,"subEventId":null,"notificationTemplateKey":null,"emailTemplateKey":null,"dueAtIso":iso(due),"status":"scheduled","suspended":false,
    "pendingCounterTracked":true,"payload":payload,"updatedDate":&at,"updatedUser":ACTOR};
    persist_message_task(db, group, key, set, false).await
}

async fn persist_message_task(
    db: &Database,
    group: Option<&str>,
    key: &str,
    set: Document,
    once: bool,
) -> mongodb::error::Result<()> {
    use mongodb::error::{Error, ErrorKind, WriteFailure};
    let mut create = doc! {"syncKey":Uuid::new_v4().to_string(),"createdDate":set.get("updatedDate"),"createdUser":set.get("updatedUser")};
    let tasks = db.collection::<Document>(TASKS);
    let filter = doc! {"taskKey":key};
    let update = if once {
        create.extend(set.clone());
        doc! {"$setOnInsert":create}
    } else {
        doc! {"$set":&set,"$setOnInsert":create}
    };
    let previous = match tasks
        .find_one_and_update(filter.clone(), update.clone())
        .upsert(true)
        .await
    {
        Ok(previous) => previous,
        Err(e) => match e.kind.as_ref() {
            ErrorKind::Command(e) if e.code == 11000 => {
                tasks.find_one_and_update(filter, update).await?
            }
            ErrorKind::Write(WriteFailure::WriteError(e)) if e.code == 11000 => {
                tasks.find_one_and_update(filter, update).await?
            }
            _ => return Err(e),
        },
    };
    if once && let Some(old) = &previous {
        if old.get("eventId") != set.get("eventId")
            || old.get("createdUser") != set.get("updatedUser")
            || old.get_str("baseGroupId").ok() != group
            || old.get("payload") != set.get("payload")
        {
            return Err(Error::custom("conflicting lifecycle message"));
        }
        return Ok(());
    }
    if previous.is_none_or(|v| v.get_bool("pendingCounterTracked") != Ok(true)) {
        adjust_pending_count(
            db,
            group,
            "scheduled-messages",
            1,
            "admin.jobs.rule.scheduled.messages",
        )
        .await?;
    }
    Ok(())
}

pub async fn suspend_event_stage_reminders(
    db: &Database,
    id: &str,
    actor: &str,
    now: &str,
) -> mongodb::error::Result<()> {
    suspend_inactive_stages(db, id, actor, now, &[]).await
}
async fn suspend_inactive_stages(
    db: &Database,
    id: &str,
    actor: &str,
    now: &str,
    active: &[String],
) -> mongodb::error::Result<()> {
    use futures_util::TryStreamExt;
    if id.is_empty() {
        return Ok(());
    }
    let tasks = db.collection::<Document>(TASKS);
    let mut filter = doc! {"eventId":id,"actionKey":"event.stage.reminder"};
    if !active.is_empty() {
        filter.insert("taskKey", doc! {"$nin":active});
    }
    let mut rows = tasks
        .find(filter.clone())
        .projection(doc! {"_id":1})
        .await?;
    while let Some(row) = rows.try_next().await? {
        filter.insert("_id", row.get("_id"));
        if let Some(previous)=tasks.find_one_and_update(filter.clone(),doc!{"$set":{"suspended":true,"pendingCounterTracked":false,"updatedDate":now,"updatedUser":actor}}).await?
 && previous.get_bool("pendingCounterTracked")==Ok(true){
 adjust_pending_count(db,previous.get_str("baseGroupId").ok().filter(|s|!s.is_empty()),"scheduled-messages",-1,"admin.jobs.rule.scheduled.messages").await?;
 }
    }
    Ok(())
}

pub async fn schedule_event_lifecycle_change(
    db: &Database,
    id: &str,
    work: &Document,
) -> mongodb::error::Result<()> {
    use myscoutee_base::domain::accounts::profile_strings;
    let text = |key: &str| work.get_str(key).unwrap_or_default().trim();
    let delivery = text("id");
    if delivery.len() != 36
        || !delivery
            .bytes()
            .all(|c| matches!(c,b'a'..=b'f'|b'0'..=b'9'|b'-'))
    {
        return Err(mongodb::error::Error::custom("invalid event delivery id"));
    }
    schedule_event_change(
        db,
        id,
        text("title"),
        text("actor"),
        &profile_strings(work, "audience"),
        text("notificationReason"),
        &format!("event-lifecycle-changed:{id}:{delivery}"),
        "event-participants",
        true,
    )
    .await
}

pub async fn schedule_watchlist_change(
    db: &Database,
    id: &str,
    title: &str,
    actor: &str,
    watchers: &[String],
    reasons: &[String],
) -> mongodb::error::Result<()> {
    let reason = myscoutee_base::common::distinct_ids(reasons.iter().map(String::as_str)).join(",");
    schedule_event_change(
        db,
        id,
        title,
        actor,
        watchers,
        &reason,
        &format!("event-watchlist-definition-changed:{id}"),
        "event-watchers",
        false,
    )
    .await
}

async fn schedule_event_change(
    db: &Database,
    id: &str,
    title: &str,
    actor: &str,
    members: &[String],
    reason: &str,
    key: &str,
    scope: &str,
    once: bool,
) -> mongodb::error::Result<()> {
    use crate::domain::platform::service::job_group_scope::event_job_group;
    use myscoutee_base::common::{distinct_ids, first_non_blank};
    let audience = distinct_ids(members.iter().map(String::as_str));
    if id.is_empty() || reason.is_empty() || audience.is_empty() {
        return Ok(());
    }
    let group = event_job_group(db, id).await?;
    let mut payload =
        doc! {"audienceUserIds":audience.join(","),"changeReasons":reason,"recipientScope":scope};
    if !title.trim().is_empty() {
        payload.insert("eventTitle", title.trim());
    }
    let at = iso(OffsetDateTime::now_utc());
    let template = "event-definition-changed-v1";
    let fields = doc! {"baseGroupId":group,"actionKey":"event.definition.changed","userId":null,"eventId":id,"subEventId":null,"notificationTemplateKey":template,"emailTemplateKey":template,"dueAtIso":&at,"status":"scheduled","suspended":false,"pendingCounterTracked":true,"payload":payload,"updatedDate":&at,"updatedUser":first_non_blank([actor,ACTOR])};
    persist_message_task(db, group, key, fields, once).await
}

fn stage_text<'a>(row: &'a Document, key: &str) -> &'a str {
    row.get_str(key).unwrap_or_default().trim()
}
fn stage_reminder_id(row: &Document, index: usize) -> String {
    let id = stage_text(row, "id");
    if !id.is_empty() {
        return id.into();
    }
    let mut slug = String::new();
    let mut sep = false;
    for ch in stage_text(row, "name").to_lowercase().chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            if sep {
                slug.push('-');
                sep = false
            }
            slug.push(ch)
        } else {
            sep = true
        }
    }
    let slug = slug.trim_matches('-');
    if slug.is_empty() {
        format!("stage-{}", index + 1)
    } else {
        slug.into()
    }
}

pub async fn sync_event_stage_reminders(
    db: &Database,
    event: &Document,
    actor: &str,
) -> mongodb::error::Result<()> {
    use crate::domain::platform::service::job_group_scope::event_job_group;
    use myscoutee_base::{
        common::{first_non_blank, parse_instant},
        domain::accounts::count,
    };
    let id = stage_text(event, "sourceId");
    if id.is_empty() || event.get_bool("generated") == Ok(true) {
        return Ok(());
    }
    let now = OffsetDateTime::now_utc();
    let at = iso(now);
    if !matches!(stage_text(event, "status"), "A" | "")
        || !stage_text(event, "cancelledAtIso").is_empty()
    {
        return suspend_event_stage_reminders(db, id, actor, &at).await;
    }
    let group = event_job_group(db, id).await?;
    let mut active = Vec::new();
    let empty = Document::new();
    for (i, item) in event
        .get_array("subEvents")
        .into_iter()
        .flatten()
        .enumerate()
    {
        let row = item.as_document().unwrap_or(&empty);
        if crate::domain::events::document::activity_event::is_tournament_stage(row) {
            continue;
        }
        let start = parse_instant(stage_text(row, "startAt")).or_else(|| {
            parse_instant(stage_text(event, "startAtIso")).and_then(|parent| {
                parent.checked_add(Duration::minutes(
                    count(row, "slotStartOffsetMinutes").clamp(0, i64::from(i32::MAX)),
                ))
            })
        });
        let Some(start) = start.filter(|s| *s > now) else {
            continue;
        };
        let sub = stage_reminder_id(row, i);
        let key = format!("event-stage-reminder:{id}:{sub}");
        active.push(key.clone());
        let occurrence = iso(start);
        if db
            .collection::<Document>(TASKS)
            .find_one(
                doc! {"taskKey":&key,"status":"completed","payload.stageStartAtIso":&occurrence},
            )
            .projection(doc! {"_id":1})
            .await?
            .is_some()
        {
            continue;
        }
        let due = (start - Duration::hours(2)).max(now);
        let mut payload = doc! {"stageStartAtIso":occurrence,"leadMinutes":"120"};
        for (key, value) in [
            ("stageName", stage_text(row, "name")),
            ("eventTitle", stage_text(event, "title")),
        ] {
            if !value.is_empty() {
                payload.insert(key, value);
            }
        }
        let template = "event-stage-reminder-v1";
        let fields = doc! {"baseGroupId":group,"actionKey":"event.stage.reminder","userId":null,"eventId":id,"subEventId":sub,"notificationTemplateKey":template,"emailTemplateKey":template,"dueAtIso":iso(due),"status":"scheduled","suspended":false,"pendingCounterTracked":true,"payload":payload,"updatedDate":&at,"updatedUser":first_non_blank([actor,ACTOR])};
        persist_message_task(db, group, &key, fields, false).await?;
    }
    suspend_inactive_stages(db, id, actor, &at, &active).await
}

pub async fn schedule_event_definition_change(
    db: &Database,
    id: &str,
    title: &str,
    actor: &str,
    members: &[String],
    reasons: &[String],
) -> mongodb::error::Result<()> {
    let reason = myscoutee_base::common::distinct_ids(reasons.iter().map(String::as_str)).join(",");
    schedule_event_change(
        db,
        id,
        title,
        actor,
        members,
        &reason,
        &format!("event-definition-changed:{id}"),
        "event-participants",
        false,
    )
    .await
}
