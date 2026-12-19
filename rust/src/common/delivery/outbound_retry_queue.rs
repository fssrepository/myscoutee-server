use super::{JobRun, OutboundRetryTask};
use mongodb::{
    Collection,
    bson::{self, DateTime, Document, doc},
    options::ReturnDocument,
};
use myscoutee_base::common::bootstrap::Error;
use std::time::Duration;
use uuid::Uuid;

pub const MAX_ATTEMPTS: i32 = 3;
pub enum DeliveryFailure {
    Temporary,
    Permanent,
    Deferred(Duration),
}
impl DeliveryFailure {
    fn code(&self) -> &'static str {
        match self {
            Self::Temporary => "IllegalStateException",
            Self::Permanent => "PermanentFailure",
            Self::Deferred(_) => "Deferred",
        }
    }
}
#[derive(Clone)]
pub struct OutboundRetryQueue {
    pub(super) collection: Collection<OutboundRetryTask>,
    pub(super) operation: &'static str,
    pub(super) delay: i64,
}
fn deadline(now: DateTime, ms: i64) -> DateTime {
    DateTime::from_millis(now.timestamp_millis().saturating_add(ms))
}

impl OutboundRetryQueue {
    pub async fn contains(&self, id: &str) -> Result<bool, Error> {
        Ok(self
            .collection
            .clone_with_type::<Document>()
            .find_one(doc! {"_id":id})
            .projection(doc! {"_id":1})
            .await?
            .is_some())
    }
    pub async fn start_original(
        &self,
        id: &str,
        request: Document,
        jobs: &[JobRun],
        now: DateTime,
    ) -> Result<bool, Error> {
        let original = doc! {"operation":self.operation,"request":request,"jobs":bson::to_bson(jobs)?,"status":"running","attemptCount":1,
        "nextAttemptAt":deadline(now,120000),"claim":"original","reportAttempts":0};
        let result = self
            .collection
            .update_one(doc! {"_id":id}, doc! {"$setOnInsert":original})
            .upsert(true)
            .await?;
        Ok(result.upserted_id.is_some())
    }
    pub async fn original_succeeded(&self, id: &str, now: DateTime) -> Result<(), Error> {
        self.collection.update_one(doc!{"_id":id,"claim":"original","status":"running"},doc!{"$set":{"status":"completed","finishedAt":now},"$unset":{"nextAttemptAt":"","claim":""}}).await?;
        Ok(())
    }
    fn next(&self, attempts: i32, now: DateTime, failure: &DeliveryFailure) -> Option<DateTime> {
        match failure {
            DeliveryFailure::Deferred(delay) => Some(deadline(now, delay.as_millis() as i64)),
            DeliveryFailure::Temporary if (1..MAX_ATTEMPTS).contains(&attempts) => Some(deadline(
                now,
                self.delay.saturating_mul(1 << (attempts - 1)),
            )),
            _ => None,
        }
    }
    pub async fn failed(
        &self,
        id: &str,
        request: Document,
        jobs: &[JobRun],
        failure: DeliveryFailure,
        now: DateTime,
        attempts: i32,
    ) -> Result<(), Error> {
        if !(1..=MAX_ATTEMPTS).contains(&attempts) || id.trim().is_empty() {
            return Err("invalid retry request".into());
        }
        let next = self.next(attempts, now, &failure);
        let status = if next.is_none() { "failed" } else { "retry" };
        let insert = doc! {"operation":self.operation,"request":request,"jobs":bson::to_bson(jobs)?,"status":status,"attemptCount":attempts,"reportAttempts":0,"nextAttemptAt":next,"lastError":failure.code()};
        self.collection
            .update_one(doc! {"_id":id}, doc! {"$setOnInsert":insert})
            .upsert(true)
            .await?;
        self.collection.update_one(doc!{"_id":id,"status":"running","claim":"original"},
 doc!{"$set":{"status":status,"nextAttemptAt":next,"lastError":failure.code()},"$unset":{"claim":""}}).await?;
        Ok(())
    }

    pub(super) async fn claim(&self, now: DateTime) -> Result<Option<OutboundRetryTask>, Error> {
        self.collection.update_many(doc!{"operation":self.operation,"status":"running","nextAttemptAt":{"$lte":now},"attemptCount":{"$gte":MAX_ATTEMPTS}},
 doc!{"$set":{"status":"failed","lastError":"OutcomeUnknown","finishedAt":now,"reportAt":now,"reportAttempts":0},"$unset":{"nextAttemptAt":"","claim":""}}).await?;
        self.collection.update_many(doc!{"operation":self.operation,"reportAt":{"$lte":now},"reportAttempts":{"$gte":MAX_ATTEMPTS},"reportClaim":{"$ne":null}},
 doc!{"$set":{"lastReportError":"OutcomeUnknown"},"$unset":{"reportAt":"","reportClaim":""}}).await?;
        let due = doc! {"operation":self.operation,"status":{"$in":["retry","running"]},"nextAttemptAt":{"$lte":now},"attemptCount":{"$lt":MAX_ATTEMPTS}};
        let update = doc! {"$set":{"status":"running","claim":Uuid::new_v4().to_string(),"nextAttemptAt":deadline(now,120000)},"$inc":{"attemptCount":1}};
        Ok(self
            .collection
            .find_one_and_update(due, update)
            .sort(doc! {"nextAttemptAt":1,"_id":1})
            .return_document(ReturnDocument::After)
            .await?)
    }
    pub(super) async fn claim_report(
        &self,
        now: DateTime,
        id: Option<&str>,
    ) -> Result<Option<OutboundRetryTask>, Error> {
        let mut due = doc! {"operation":self.operation,"reportAt":{"$ne":null,"$lte":now},"reportAttempts":{"$lt":MAX_ATTEMPTS}};
        if let Some(id) = id {
            due.insert("_id", id);
        }
        let update = doc! {"$set":{"reportClaim":Uuid::new_v4().to_string(),"reportAt":deadline(now,120000)},"$inc":{"reportAttempts":1}};
        Ok(self
            .collection
            .find_one_and_update(due, update)
            .sort(doc! {"reportAt":1,"_id":1})
            .return_document(ReturnDocument::After)
            .await?)
    }
    pub(super) async fn finish(
        &self,
        task: &OutboundRetryTask,
        failure: Option<DeliveryFailure>,
    ) -> Result<Option<OutboundRetryTask>, Error> {
        let now = DateTime::now();
        let next = failure
            .as_ref()
            .and_then(|f| self.next(task.attempt_count, now, f));
        let status = if failure.is_none() {
            "completed"
        } else if next.is_none() {
            "failed"
        } else {
            "retry"
        };
        let mut fields = doc! {"status":status,"lastError":failure.as_ref().map(DeliveryFailure::code),"finishedAt":now};
        let mut unset = doc! {"claim":""};
        let mut update = doc! {};
        let deferred = matches!(failure, Some(DeliveryFailure::Deferred(_)));
        if deferred {
            update.insert("$inc", doc! {"attemptCount":-1});
        } else {
            fields.insert("reportAt", now);
            fields.insert("reportAttempts", 0);
            unset.insert("reportClaim", "");
        }
        if let Some(at) = next {
            fields.insert("nextAttemptAt", at);
        } else {
            unset.insert("nextAttemptAt", "");
        }
        update.insert("$set", fields);
        update.insert("$unset", unset);
        let result = self
            .collection
            .update_one(
                doc! {"_id":&task.id,"status":"running","claim":task.claim.as_deref()},
                update,
            )
            .await?;
        if deferred || result.matched_count == 0 {
            return Ok(None);
        }
        self.claim_report(now, Some(&task.id)).await
    }
    pub(super) async fn complete_report(
        &self,
        task: &OutboundRetryTask,
        failure: Option<DeliveryFailure>,
    ) -> Result<(), Error> {
        let mut fields = doc! {"lastReportError":failure.as_ref().map(DeliveryFailure::code)};
        let mut unset = doc! {"reportClaim":""};
        if let Some(at) = failure
            .as_ref()
            .and_then(|f| self.next(task.report_attempts.unwrap_or(0), DateTime::now(), f))
        {
            fields.insert("reportAt", at);
        } else {
            unset.insert("reportAt", "");
        }
        self.collection
            .update_one(
                doc! {"_id":&task.id,"reportClaim":task.report_claim.as_deref()},
                doc! {"$set":fields,"$unset":unset},
            )
            .await?;
        Ok(())
    }
    pub(super) async fn next_due(&self) -> Result<Option<DateTime>, Error> {
        let c = self.collection.clone_with_type::<Document>();
        let mut due = None::<DateTime>;
        for field in ["nextAttemptAt", "reportAt"] {
            let mut query = doc! {"operation":self.operation,field:{"$ne":null}};
            if field == "nextAttemptAt" {
                query.insert("status", doc! {"$in":["running","retry"]});
            }
            if let Some(doc) = c
                .find_one(query)
                .projection(doc! {field:1})
                .sort(doc! {field:1,"_id":1})
                .await?
            {
                let t = *doc.get_datetime(field)?;
                due = Some(due.map_or(t, |prev| prev.min(t)));
            }
        }
        Ok(due)
    }
}
