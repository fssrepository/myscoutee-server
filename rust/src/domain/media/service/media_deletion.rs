use crate::common::delivery::{
    DeliveryFailure, Handler, JobRun, OutboundRetryQueue, OutboundRetryTask, OutboundRetryWorker,
};
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{DateTime, doc},
};
use myscoutee_base::{
    common::{
        bootstrap::Error,
        changes::{Changes, Subscription},
        iso,
    },
    domain::media::{
        DELETION_JOB,
        document::MediaDeletion,
        service::{
            MediaDeletionProcessor, MediaDeletionWorker,
            media_deletion_processor::{BATCH_SIZE, MAX_ATTEMPTS},
        },
    },
};
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use tokio::time::Instant;

pub async fn register_retries(
    worker: &OutboundRetryWorker,
    stream: &Changes,
    deletions: &MediaDeletionWorker,
) -> Result<(), Error> {
    let processor = deletions.processor.clone();
    let send: Handler = Arc::new(move |task| {
        let processor = processor.clone();
        Box::pin(async move { retry(&processor, &task).await })
    });
    let db = deletions.processor.db.clone();
    let outcome: Handler = Arc::new(move |task| {
        let db = db.clone();
        Box::pin(async move {
            if task.status != "failed" {
                return Ok(());
            }
            let batch = task
                .request
                .get_str("batch")
                .ok()
                .filter(|s| !s.is_empty())
                .ok_or(DeliveryFailure::Permanent)?;
            db.collection::<MediaDeletion>(MediaDeletion::COLLECTION).update_many(doc!{"retryTaskId":batch,"status":{"$in":["retry","processing"]}},
 doc!{"$set":{"status":"failed","lastError":task.last_error.as_deref()},"$unset":{"nextAttemptAt":"","claim":""}}).await.map_err(|_|DeliveryFailure::Temporary)?;
            Ok(())
        })
    });
    let queue = worker
        .register(
            stream,
            deletions.registry.clone(),
            "mediaDeletionRetries",
            DELETION_JOB,
            send,
            Some(outcome),
        )
        .await?;
    let db = deletions.processor.db.clone();
    stream.watch(Subscription {
        name: "media-deletion-failure-handoff",
        collections: vec![MediaDeletion::COLLECTION],
        fields: vec!["status", "nextAttemptAt"],
        before_wakeup: None,
        disconnect: None,
        run: Arc::new(move || {
            let (db, queue) = (db.clone(), queue.clone());
            Box::pin(async move {
                handoff_failures(&db, &queue)
                    .await
                    .map_err(mongodb::error::Error::custom)
            })
        }),
    });
    Ok(())
}

async fn retry(
    p: &MediaDeletionProcessor,
    task: &OutboundRetryTask,
) -> Result<(), DeliveryFailure> {
    let group = task
        .request
        .get_str("baseGroupId")
        .ok()
        .filter(|s| !s.is_empty());
    let batch = task
        .request
        .get_str("batch")
        .ok()
        .filter(|s| !s.is_empty())
        .ok_or(DeliveryFailure::Permanent)?;
    p.process(group, DateTime::now(), Some(batch), None)
        .await
        .map_err(|_| DeliveryFailure::Temporary)?;
    let remaining =
        p.db.collection::<MediaDeletion>(MediaDeletion::COLLECTION)
            .find(doc! {"retryTaskId":batch})
            .await
            .map_err(|_| DeliveryFailure::Temporary)?
            .try_collect::<Vec<_>>()
            .await
            .map_err(|_| DeliveryFailure::Temporary)?;
    if remaining
        .iter()
        .any(|i| matches!(i.status.as_str(), "retry" | "processing"))
    {
        return Err(DeliveryFailure::Temporary);
    }
    if remaining.iter().any(|i| i.status == "failed") {
        return Err(DeliveryFailure::Permanent);
    }
    Ok(())
}

async fn handoff_failures(
    db: &Database,
    queue: &OutboundRetryQueue,
) -> Result<Option<Instant>, Error> {
    let c = db.collection::<MediaDeletion>(MediaDeletion::COLLECTION);
    let now = DateTime::now();
    c.update_many(
        doc! {"status":"processing","nextAttemptAt":{"$lte":now},"attempts":{"$lt":MAX_ATTEMPTS}},
        doc! {"$set":{"status":"retry","lastError":"OutcomeUnknown"},"$unset":{"claim":""}},
    )
    .await?;
    c.update_many(doc!{"status":{"$in":["retry","processing"]},"nextAttemptAt":{"$lte":now},"attempts":{"$gte":MAX_ATTEMPTS}},
 doc!{"$set":{"status":"failed","lastError":"OutcomeUnknown"},"$unset":{"claim":"","nextAttemptAt":""}}).await?;
    let failed = c
        .find(doc! {"status":"retry"})
        .limit(BATCH_SIZE)
        .await?
        .try_collect::<Vec<_>>()
        .await?;
    let mut batches = BTreeMap::<String, Vec<MediaDeletion>>::new();
    for item in failed {
        let batch = if let Some(batch) = &item.retry_task_id {
            batch.clone()
        } else {
            let created = iso(time::OffsetDateTime::from_unix_timestamp_nanos(
                i128::from(item.created_at.timestamp_millis()) * 1000000,
            )?);
            let id = format!("legacy:{}:{created}", item.id);
            c.update_one(
                doc! {"_id":&item.id,"retryTaskId":null},
                doc! {"$set":{"retryTaskId":&id}},
            )
            .await?;
            id
        };
        batches.entry(batch).or_default().push(item);
    }
    for (batch, items) in batches {
        if queue.contains(&batch).await? {
            continue;
        }
        let first = &items[0];
        let jobs = first
            .retry_job_started_at_iso
            .as_ref()
            .map(|started| JobRun {
                rule_key: DELETION_JOB.into(),
                group_id: first.base_group_id.clone(),
                started_at_iso: Some(started.clone()),
            })
            .into_iter()
            .collect::<Vec<_>>();
        let attempts = items.iter().map(|i| i.attempts).max().unwrap_or(1).max(1);
        queue.failed(&batch,doc!{"batch":&batch,"baseGroupId":first.base_group_id.as_deref().unwrap_or_default()},&jobs,DeliveryFailure::Temporary,now,attempts).await?;
    }
    let next = c
        .find_one(doc! {"status":"processing"})
        .sort(doc! {"nextAttemptAt":1})
        .await?;
    Ok(next.and_then(|m| m.next_attempt_at).map(|t| {
        Instant::now()
            + Duration::from_millis(
                t.timestamp_millis()
                    .saturating_sub(DateTime::now().timestamp_millis())
                    .max(0) as u64,
            )
    }))
}
