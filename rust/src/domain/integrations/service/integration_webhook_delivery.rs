use crate::common::delivery::{DeliveryFailure, Handler, JobRun, OutboundRetryWorker};
use mongodb::bson::{DateTime, doc};
use myscoutee_base::{
    common::{bootstrap::Error, changes::Changes, iso},
    domain::integrations::{
        IntegrationWebhookDelivery as Delivery,
        controller::integration_webhook::{JOB, Worker},
    },
};
use std::{sync::Arc, time::Duration};
use time::OffsetDateTime;

pub async fn register_retries(
    retries: &OutboundRetryWorker,
    stream: &Changes,
    worker: Worker,
) -> Result<(), Error> {
    let retry = worker.clone();
    let send: Handler = Arc::new(move |task| {
        let sender = retry.clone();
        Box::pin(async move {
            let id = task
                .request
                .get_str("deliveryId")
                .map_err(|_| DeliveryFailure::Permanent)?;
            let Some(mut row) = sender
                .registry
                .db
                .collection::<Delivery>(Delivery::COLLECTION)
                .find_one(doc! {"_id":id})
                .await
                .map_err(|_| DeliveryFailure::Temporary)?
            else {
                return Ok(());
            };
            if row.status == "SENT" {
                return Ok(());
            }
            if row.status == "FAILED" {
                return Err(DeliveryFailure::Permanent);
            }
            row.attempt_count = Some(task.attempt_count - 1);
            sender
                .retry(&mut row)
                .await
                .map_err(|_| DeliveryFailure::Temporary)?;
            if row.last_error == "retry_worker_throttled" {
                return Err(DeliveryFailure::Deferred(Duration::from_secs(1)));
            }
            match row.status.as_str() {
                "FAILED" => Err(DeliveryFailure::Permanent),
                "SENT" => Ok(()),
                _ => Err(DeliveryFailure::Temporary),
            }
        })
    });
    let deliveries = worker
        .registry
        .db
        .collection::<Delivery>(Delivery::COLLECTION);
    let outcome: Handler = Arc::new(move |task| {
        let rows = deliveries.clone();
        Box::pin(async move {
            let id = task
                .request
                .get_str("deliveryId")
                .map_err(|_| DeliveryFailure::Permanent)?;
            let status = match task.status.as_str() {
                "completed" => "SENT",
                "failed" => "FAILED",
                _ => "RETRY",
            };
            let mut fields = doc! {"status":status,"attemptCount":task.attempt_count};
            let update = if let Some(date) = task.next_attempt_at {
                let next = OffsetDateTime::from_unix_timestamp_nanos(
                    i128::from(date.timestamp_millis()) * 1_000_000,
                )
                .map_err(|_| DeliveryFailure::Permanent)?;
                fields.insert("nextAttemptAtIso", iso(next));
                doc! {"$set":fields}
            } else {
                doc! {"$set":fields,"$unset":{"nextAttemptAtIso":""}}
            };
            rows.update_one(
                doc! {"_id":id,"attemptCount":{"$lte":task.attempt_count}},
                update,
            )
            .await
            .map_err(|_| DeliveryFailure::Temporary)?;
            Ok(())
        })
    });
    let queue = retries
        .register(
            stream,
            worker.registry.clone(),
            "integrationWebhookRetries",
            "webhook-delivery",
            send,
            Some(outcome),
        )
        .await?;
    worker.watch(
        stream,
        Some(Arc::new(move |id, group, count| {
            let q = queue.clone();
            Box::pin(async move {
                let request =
                    doc! {"deliveryId":&id,"baseGroupId":group.as_deref().unwrap_or_default()};
                q.failed(
                    &id,
                    request,
                    &[JobRun {
                        rule_key: JOB.into(),
                        group_id: group,
                        started_at_iso: None,
                    }],
                    DeliveryFailure::Temporary,
                    DateTime::now(),
                    count,
                )
                .await
            })
        })),
    );
    Ok(())
}
