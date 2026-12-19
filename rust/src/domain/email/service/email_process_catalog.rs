use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
    error::Result,
};
use serde_json::{Value, json};

pub async fn enabled_templates(db: &Database, group: Option<&str>) -> Result<Vec<Document>> {
    db.collection::<Document>("emailTemplates")
        .find(doc! {"baseGroupId":group,"enabled":true})
        .projection(doc! {"_id":0,"templateKey":1,"name":1,"category":1,"description":1})
        .sort(doc! {"templateKey":1})
        .await?
        .try_collect()
        .await
}

pub async fn recent_task_results(db: &Database, group: Option<&str>) -> Result<Vec<Value>> {
    let rows = db.collection::<Document>("scheduledMessageTasks")
 .find(doc!{"baseGroupId":group,"lastRunAtIso":{"$ne":null}})
 .projection(doc!{"_id":0,"taskKey":1,"lastRunAtIso":1,"lastRunStatus":1,"lastRunDetail":1,"lastRunCount":1,"status":1,"dueAtIso":1})
 .sort(doc!{"lastRunAtIso":-1}).limit(12).await?;
    rows.map_ok(|task| {
        let due = if task.get_str("status") == Ok("scheduled") {
            task.get_str("dueAtIso").ok()
        } else {
            Some("")
        };
        json!({
            "taskKey":task.get("taskKey"),"lastRunAtIso":task.get("lastRunAtIso"),
            "status":task.get("lastRunStatus"),"detail":task.get("lastRunDetail"),
            "affectedCount":task.get("lastRunCount"),"nextDueAtIso":due
        })
    })
    .try_collect()
    .await
}
