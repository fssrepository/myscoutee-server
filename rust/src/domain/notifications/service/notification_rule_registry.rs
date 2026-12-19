use mongodb::{bson::doc, options::ReturnDocument};
use myscoutee_base::{
    common::{bootstrap::Error, iso, parse_exact_instant},
    domain::notifications::{NotificationRuleConfig, service::notification_rule_registry::JobRule},
};
use time::OffsetDateTime;
pub async fn record_retry_outcome(
    rule: &JobRule,
    started: &str,
    attempt: i32,
    result: &str,
    detail: &str,
) -> Result<(), Error> {
    let start = parse_exact_instant(started).ok_or("invalid retry timestamp")?;
    if !(2..=3).contains(&attempt) || !matches!(result, "retry" | "completed" | "failed") {
        return Err("invalid retry outcome".into());
    }
    let id = format!("retry:{started}:{attempt}");
    let (status, count) = if result == "completed" {
        ("completed", 1)
    } else {
        ("failed", 0)
    };
    let now = OffsetDateTime::now_utc();
    let history = doc! {"id":&id,"trigger":"scheduled","runnerUser":"outbound-retry","startedAtIso":started,"finishedAtIso":iso(now),
    "durationMillis":(now-start).whole_milliseconds().max(0) as i64,"processedCount":count,"status":status,"detail":detail};
    let c = rule
        .registry
        .db
        .collection::<NotificationRuleConfig>(NotificationRuleConfig::COLLECTION);
    let filter =
        doc! {"baseGroupId":rule.group.as_deref(),"ruleKey":&rule.key,"runHistory.id":{"$ne":id}};
    c.update_one(
        filter,
        doc! {"$push":{"runHistory":{"$position":0,"$slice":12,"$each":[history]}}},
    )
    .await?;
    let current = doc! {"baseGroupId":rule.group.as_deref(),"ruleKey":&rule.key,"runState.startedAtIso":started,
    "$or":[{"runState.lastRetryAttempt":{"$exists":false}},{"runState.lastRetryAttempt":{"$lt":attempt}}]};
    let fields = doc! {"runState.lastRetryAttempt":attempt,"runState.currentStatus":status,"runState.lastRunStatus":status,"runState.lastRunDetail":detail,
    "runState.progressDetail":detail,"runState.finishedAtIso":iso(now),"runState.progressPercent":100};
    if let Some(saved) = c
        .find_one_and_update(current, doc! {"$set":fields})
        .return_document(ReturnDocument::After)
        .await?
    {
        rule.registry.broadcast(&saved)
    }
    Ok(())
}
