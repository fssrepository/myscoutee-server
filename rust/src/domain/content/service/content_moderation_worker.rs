use super::super::dto::content_moderation_dtos::{Decision, Reviewer};
use super::content_moderation::{ITEMS, Review, STATES, number, state};
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    bson::{Bson, Document, doc},
    error::{Error, Result},
};
use myscoutee_base::{
    common::{
        changes::{Changes, Subscription},
        iso,
        redis::Client,
    },
    domain::{
        chat::controller::chats::ChatState,
        notifications::service::notification_rule_registry::{
            JobAdmission, JobRule, NotificationRuleRegistry,
        },
    },
};
use std::{collections::HashMap, sync::Arc, time::Duration};
use time::OffsetDateTime;
use tokio::time::Instant;

const RULE: &str = "content-auto-approve";
fn withheld() -> Document {
    doc! {"$in":["under-review","rejected","blocked"]}
}

pub fn watch(
    stream: &Changes,
    registry: Arc<NotificationRuleRegistry>,
    chats: ChatState,
    redis: Client,
) {
    stream.watch(Subscription {
        name: RULE,
        collections: vec![ITEMS, STATES, "notificationRuleConfigs"],
        fields: vec![
            "status",
            "deleted",
            "settings",
            "pending",
            "enabled",
            "timing",
            "scheduleSlots",
        ],
        before_wakeup: None,
        disconnect: None,
        run: Arc::new(move || {
            let registry = registry.clone();
            let chats = chats.clone();
            let redis = redis.clone();
            Box::pin(async move {
                let review = Review {
                    db: &registry.db,
                    demo: registry.demo,
                    chats: &chats,
                    redis: &redis,
                };
                review.run(&registry).await
            })
        }),
    });
}

impl Review<'_> {
    async fn run(&self, registry: &Arc<NotificationRuleRegistry>) -> Result<Option<Instant>> {
        let rules = registry.configured_groups(RULE).await?;
        if rules.is_empty() {
            return Ok(None);
        }
        let mut queue = self
            .db
            .collection::<Document>(STATES)
            .find(doc! {"pending.0":{"$exists":true}})
            .projection(doc! {"pending":1})
            .await?;
        let mut pending = HashMap::new();
        while let Some(mut row) = queue.try_next().await? {
            if let Some(Bson::Array(mutations)) = row.remove("pending") {
                pending.insert(row.get_str("_id").unwrap_or_default().to_owned(), mutations);
            }
        }
        if pending.is_empty()
            && self
                .db
                .collection::<Document>(ITEMS)
                .find_one(doc! {"status":withheld(),"deleted":{"$ne":true}})
                .projection(doc! {"_id":1})
                .await?
                .is_none()
        {
            return Ok(None);
        }
        let mut failure = None;
        for job in rules {
            let id = job
                .group
                .as_ref()
                .map(|g| format!("group:{g}"))
                .unwrap_or_else(|| "global".into());
            if let Err(e) = self
                .run_group(&job, &id, pending.remove(&id).unwrap_or_default())
                .await
            {
                failure = Some(e);
            }
        }
        if let Some(e) = failure {
            return Err(e);
        }
        Ok(Some(Instant::now() + Duration::from_secs(60)))
    }

    async fn run_group(&self, job: &JobRule, id: &str, pending: Vec<Bson>) -> Result<()> {
        // Finish committed decisions even if automatic approval has been suspended.
        for entry in pending {
            let Bson::Document(mutation) = entry else {
                return Err(Error::custom("invalid moderation mutation"));
            };
            self.publish(id, mutation)
                .await
                .map_err(|e| Error::custom(e.to_string()))?;
        }
        let now = OffsetDateTime::now_utc();
        let Some(run) = job
            .begin(
                JobAdmission::Scheduled,
                "Content approval started.",
                RULE,
                now,
            )
            .await?
        else {
            return Ok(());
        };
        match self.approve_due(job.group.as_deref(), now).await {
            Ok(n) => {
                run.finish(n, "completed", "Content approval completed.")
                    .await?;
            }
            Err(e) => {
                run.finish(0, "failed", "Content approval failed.").await?;
                return Err(e);
            }
        }
        Ok(())
    }
    pub async fn approve_due(&self, group: Option<&str>, now: OffsetDateTime) -> Result<i32> {
        let current = state(self.db, group, false).await?;
        let settings = current
            .get_document("settings")
            .map_err(|_| Error::custom("missing moderation settings"))?;
        let mut filter = doc! {"workspaceGroupId":group,"deleted":{"$ne":true}};
        let (mode, actor, sort) = if settings.get_bool("enabled") == Ok(true) {
            let categories = settings
                .get_array("categories")
                .map(Vec::as_slice)
                .unwrap_or_default();
            if settings.get_bool("autoApprove") != Ok(true) || categories.is_empty() {
                return Ok(0);
            }
            let before = iso(now - time::Duration::minutes(number(settings, "delayMinutes")));
            filter.insert("status", "under-review");
            filter.insert("category", doc! {"$in":categories.to_vec()});
            filter.insert("submittedAtIso", doc! {"$lte":before});
            ("auto", RULE, "submittedAtIso")
        } else {
            filter.insert("status", withheld());
            ("disable", "content-moderation-disabled", "_id")
        };
        let actor = Reviewer {
            id: actor.into(),
            ..Default::default()
        };
        let mut rows = self
            .db
            .collection::<Document>(ITEMS)
            .find(filter)
            .sort(doc! {sort:1})
            .projection(doc! {"version":1})
            .limit(100)
            .await?;
        let mut changed = 0;
        while let Some(row) = rows.try_next().await? {
            let id = row
                .get_str("_id")
                .map_err(|_| Error::custom("invalid moderation item"))?;
            let version = number(&row, "version");
            let q = Decision {
                command_id: format!("{mode}:{id}:{version}"),
                expected_version: version,
                status: "accepted".into(),
                ..Default::default()
            };
            match self.change(group, id, q, &actor, mode == "disable").await {
                Ok(_) => changed += 1,
                Err(StatusCode::CONFLICT) => continue,
                Err(e) => return Err(Error::custom(e.to_string())),
            }
        }
        Ok(changed)
    }
}
