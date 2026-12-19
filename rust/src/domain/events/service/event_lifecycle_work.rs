use super::activities_members::text;
use crate::common::delivery::lifecycle;
use crate::domain::{
    accounts::service::user_activity_counters::refresh_event_source_counters,
    affinity::service::affinity_recompute_task::event_changed,
    chat::service::chat_attachment_lifecycle::project_attachment,
    email::service::scheduled_message_task::schedule_event_lifecycle_change,
};
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
    error::{Error, Result},
};
use myscoutee_base::common::changes::Changes;
use myscoutee_base::domain::{
    accounts::AccountLogin,
    notifications::{NotificationDelivery, NotificationIntent, Outbox},
};
use std::sync::Arc;
use tokio::time::Instant;

pub(super) use crate::common::delivery::lifecycle::next_version as next_event_version;

pub async fn ensure_index(db: &Database) -> Result<()> {
    lifecycle::ensure_index(db, "events").await
}
pub async fn deliver(db: &Database, event: &Document) -> Result<()> {
    deliver_pending(db, event, None).await
}

async fn deliver_pending(
    db: &Database,
    event: &Document,
    outbox: Option<&Outbox<'_>>,
) -> Result<()> {
    let source = text(event, "sourceId");
    let Ok(pending) = event.get_array("lifecycleWork") else {
        return Ok(());
    };
    for item in pending {
        let work = item
            .as_document()
            .ok_or_else(|| Error::custom("invalid lifecycle delivery"))?;
        let key = text(work, "id");
        if key.is_empty() {
            return Err(Error::custom("missing lifecycle delivery id"));
        }
        let profile = work.get_bool("profileStatus") == Ok(true);
        // Only the database's configured worker owns profile notifications.
        if profile && outbox.is_none() {
            continue;
        }
        let revision = work
            .get_i64("revision")
            .or_else(|_| work.get_i32("revision").map(i64::from))
            .unwrap_or(-1);
        project_attachment(
            db,
            "event",
            source,
            revision,
            work.get_bool("available") == Ok(true),
            text(work, "attachmentReason"),
        )
        .await?;
        if profile {
            if let (Some(outbox), Ok(notice)) = (outbox, work.get_document("notification")) {
                let intent: NotificationIntent = mongodb::bson::from_document(notice.clone())?;
                let scoped = Outbox {
                    group: event
                        .get_str("workspaceGroupId")
                        .ok()
                        .filter(|v| !v.is_empty()),
                    ..*outbox
                };
                scoped
                    .enqueue_once(&format!("event-lifecycle:{key}"), &intent)
                    .await
                    .map_err(|e| Error::custom(e.to_string()))?;
            }
        } else {
            if !text(work, "notificationReason").is_empty() {
                schedule_event_lifecycle_change(db, source, work).await?
            }
            event_changed(db, source, text(work, "actor")).await?;
            refresh_event_source_counters(db, source)
                .await
                .map_err(Error::custom)?;
        }
        lifecycle::complete(db, "events", event, key).await?;
    }
    Ok(())
}

pub fn watch(stream: &Changes, db: Database, login: Arc<AccountLogin>, demo: bool) {
    lifecycle::watch(stream, db, "EventLifecycleWork", "events", move |db| {
        let login = login.clone();
        async move { recover(&db, &login.roles(demo).outbox).await }
    });
}

async fn recover(db: &Database, outbox: &Outbox<'_>) -> Result<Option<Instant>> {
    lifecycle::recover(
        db,
        "events",
        doc! {"sourceId":1,"workspaceGroupId":1,"lifecycleWork":1},
        |row| async move { deliver_pending(db, &row, Some(outbox)).await },
    )
    .await
}

use super::{
    event_cancellation::EventAction,
    event_join::{
        event_bucket, event_counter_delta, join_event_record, join_has, join_result, join_snapshot,
    },
    event_member_actions::EventApproval,
    event_participation_tree::restore_event_status,
};
use crate::domain::{
    access::security::member_policy_facts::event_member_allowed,
    email::service::scheduled_message_task::sync_event_stage_reminders,
};
use axum::http::StatusCode;
use mongodb::options::UpdateOneModel;
use myscoutee_base::common::iso;
use serde_json::{Value, json};
use time::OffsetDateTime;
use uuid::Uuid;
const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;

#[derive(Default)]
struct LifecyclePlan {
    silent: bool,
    available: bool,
    attachment_reason: Option<&'static str>,
    notification_reason: Option<&'static str>,
    audience: Vec<String>,
}

impl EventAction {
    async fn save_lifecycle(
        &self,
        db: &Database,
        plan: LifecyclePlan,
        patch: impl Fn(&Document, &str) -> Document,
    ) -> std::result::Result<(), StatusCode> {
        let silent = plan.silent;
        self.persist_lifecycle(db, plan, patch).await?;
        if silent {
            return Ok(());
        }
        self.deliver_lifecycle(db).await
    }
    pub(super) async fn save_stage_copies(
        &self,
        db: &Database,
        patch: impl Fn(&Document, &str) -> Document,
    ) -> std::result::Result<(), StatusCode> {
        self.persist_lifecycle(
            db,
            LifecyclePlan {
                silent: true,
                ..Default::default()
            },
            patch,
        )
        .await
    }
    // Save the delivery on the preferred copy with the same version check as the event change.
    async fn persist_lifecycle(
        &self,
        db: &Database,
        plan: LifecyclePlan,
        patch: impl Fn(&Document, &str) -> Document,
    ) -> std::result::Result<(), StatusCode> {
        let events = db.collection::<Document>("events");
        let mut rows = events
            .find(doc! {"sourceId":&self.id,"workspaceGroupId":self.event.get("workspaceGroupId")})
            .await
            .map_err(|_| STORAGE)?;
        let mut writes = Vec::new();
        let mut primary = false;
        let now = iso(OffsetDateTime::now_utc());
        while let Some(row) = rows.try_next().await.map_err(|_| STORAGE)? {
            let revision = next_event_version(&row);
            let selected = row.get("_id") == self.event.get("_id");
            primary |= selected;
            let mut fields = patch(&row, &now);
            if fields.is_empty() {
                continue;
            }
            fields.extend(doc! {"version":revision,"updatedDate":&now,"updatedUser":&self.actor});
            if !fields.contains_key("admins") {
                fields.insert("admins", self.before.get("admins"));
            }
            if selected && !plan.silent {
                let mut pending = row.get_array("lifecycleWork").cloned().unwrap_or_default();
                if pending.len() >= 32 {
                    return Err(STORAGE);
                }
                pending.push(doc!{"id":Uuid::new_v4().to_string(),"revision":revision,"actor":&self.actor,"available":plan.available,"attachmentReason":plan.attachment_reason,"notificationReason":plan.notification_reason,"title":row.get("title"),"audience":&plan.audience}.into());
                fields.insert("lifecycleWork", pending);
            }
            let filter = doc! {"_id":row.get("_id"),"version":row.get("version")};
            writes.push(
                UpdateOneModel::builder()
                    .namespace(events.namespace())
                    .filter(filter)
                    .update(doc! {"$set":fields})
                    .build(),
            );
        }
        if !primary || writes.is_empty() {
            return Err(StatusCode::CONFLICT);
        }
        let size = writes.len();
        if db
            .client()
            .bulk_write(writes)
            .await
            .map_err(|_| STORAGE)?
            .matched_count
            != size as i64
        {
            return Err(StatusCode::CONFLICT);
        }
        if plan.silent {
            return event_changed(db, &self.id, &self.actor)
                .await
                .map_err(|_| STORAGE);
        }
        Ok(())
    }
    pub async fn deliver_lifecycle(&self, db: &Database) -> std::result::Result<(), StatusCode> {
        let primary = db
            .collection::<Document>("events")
            .find_one(doc! {"_id":self.event.get("_id")})
            .await
            .map_err(|_| STORAGE)?
            .ok_or(STORAGE)?;
        sync_event_stage_reminders(db, &primary, &self.actor)
            .await
            .map_err(|_| STORAGE)?;
        deliver(db, &primary).await.map_err(|_| STORAGE)?;
        refresh_event_source_counters(db, &self.id).await
    }
    pub async fn restore(
        &self,
        db: &Database,
        user: &Document,
    ) -> std::result::Result<(Value, Option<EventApproval>), StatusCode> {
        let (changed, joined, reason) = if !self.admin {
            let (changed, joined) = self.restore_participation(db).await?;
            (changed, joined, (!changed).then_some("restore-unavailable"))
        } else if !event_member_allowed(db, "event.restore", &self.id, user)
            .await
            .map_err(|_| STORAGE)?
        {
            (false, None, Some("forbidden"))
        } else {
            let changed =
                text(&self.event, "status") == "T" || self.event.get_bool("isTrashed") == Ok(true);
            self.save_lifecycle(db,LifecyclePlan{available:true,..Default::default()},|row,_|{
 doc!{"status":restore_event_status(text(row,"statusBeforeSuppression")),"statusBeforeSuppression":null,"trashedAtIso":null}
 }).await?;
            (changed, None, (!changed).then_some("already-applied"))
        };
        let event = join_event_record(db, &self.id, false)
            .await?
            .unwrap_or_default();
        let snapshot = join_snapshot(db, &self.id).await?;
        let membership = if !changed {
            "unchanged"
        } else if join_has(&snapshot, "acceptedMemberUserIds", &self.actor) {
            "accepted"
        } else if join_has(&snapshot, "pendingMemberUserIds", &self.actor) {
            "pending"
        } else if join_has(&snapshot, "invitedMemberUserIds", &self.actor) {
            "invited"
        } else {
            "restored"
        };
        let mut result = join_result(&event, &snapshot, &self.id, "", membership, "", "", changed);
        result["action"] = json!("restore");
        result["reason"] = json!(reason);
        if changed {
            result["counterDelta"] = event_counter_delta(
                &event,
                "trash",
                event_bucket(&event, &snapshot, &self.actor),
            );
        }
        Ok((result, joined))
    }
}

use crate::domain::payments::service::{
    payment::PaymentError, payment_refund::cancel_event_booking,
};
impl EventAction {
    async fn lifecycle_audience(&self, db: &Database, accepted_only: bool) -> Result<Vec<String>> {
        use super::activities_resources::event_resource_records;
        use myscoutee_base::{common::distinct_ids, domain::accounts::profile_strings};
        let mut ids = profile_strings(&self.before, "acceptedMemberUserIds");
        if !accepted_only {
            for key in [
                "pendingMemberUserIds",
                "invitedMemberUserIds",
                "pendingRequestMemberUserIds",
            ] {
                ids.extend(profile_strings(&self.before, key))
            }
            for record in event_resource_records(db, &self.id).await? {
                ids.push(text(&record, "assetOwnerUserId").into());
                if let Ok(groups) = record.get_document("assetSettingsByType") {
                    for group in groups.values().filter_map(|v| v.as_document()) {
                        for row in group.values().filter_map(|v| v.as_document()) {
                            ids.push(text(row, "addedByUserId").into())
                        }
                    }
                }
                if let Ok(groups) = record.get_document("supplyContributionEntriesByAssetId") {
                    for group in groups.values().filter_map(|v| v.as_array()) {
                        for row in group.iter().filter_map(|v| v.as_document()) {
                            ids.push(text(row, "userId").into())
                        }
                    }
                }
            }
        }
        Ok(distinct_ids(
            ids.iter().filter(|s| **s != self.actor).map(String::as_str),
        ))
    }

    pub async fn trash_as_organizer(
        &self,
        db: &Database,
        user: &Document,
        demo: bool,
        slot: &str,
    ) -> std::result::Result<Value, PaymentError> {
        if !self.admin || !event_member_allowed(db, "event.delete", &self.id, user).await? {
            return Ok(self
                .lifecycle_result(db, "trash", Some("forbidden"), false)
                .await?);
        }
        let changed = text(&self.event, "status") != "T";
        cancel_event_booking(db, user, &self.event, slot, demo).await?;
        let audience = self.lifecycle_audience(db, false).await?;
        let mode = if demo { "DEMO" } else { "REAL" };
        let plan = LifecyclePlan {
            available: false,
            attachment_reason: Some("trashed"),
            silent: false,
            notification_reason: Some("deleted"),
            audience,
        };
        self.save_lifecycle(db,plan,|row,now|{
 let mut fields=doc!{"status":"T","trashedAtIso":now};
 let status=super::event_ownership::stored_status(row);
 if status!="T"{fields.insert("statusBeforeSuppression",status);}
 if text(row,"cancelledAtIso").is_empty(){
 fields.extend(doc!{"cancelledAtIso":now,"cancelledByUserId":&self.actor,"cancellationSessionMode":mode,"cancellationRefundsComplete":false});
 }
 fields
 }).await?;
        let mut result = self.lifecycle_result(db, "trash", None, changed).await?;
        if changed {
            result["counterDelta"] = event_counter_delta(
                &self.event,
                event_bucket(&self.event, &self.before, &self.actor),
                "trash",
            );
        }
        Ok(result)
    }
}

impl EventAction {
    pub async fn update_chat_status(&self, db: &Database, status: &str) -> Result<()> {
        db.collection::<Document>("chats").update_many(doc!{"eventId":&self.id,"ownerStatus":{"$ne":status}},doc!{"$set":{"ownerStatus":status,"revision":(OffsetDateTime::now_utc().unix_timestamp_nanos()/1_000_000) as i64}}).await?;
        Ok(())
    }
    pub async fn publication_result(
        &self,
        db: &Database,
        action: &str,
        changed: bool,
    ) -> std::result::Result<Value, StatusCode> {
        super::event_participation_ticket::reconcile_participation(db, &self.id, None)
            .await
            .map_err(|_| STORAGE)?;
        refresh_event_source_counters(db, &self.id).await?;
        let after = join_event_record(db, &self.id, false)
            .await?
            .unwrap_or_default();
        let snapshot = join_snapshot(db, &self.id).await?;
        let mut result = join_result(
            &after,
            &snapshot,
            &self.id,
            "",
            &super::event_ownership::stored_status(&after).to_ascii_lowercase(),
            "",
            "",
            changed,
        );
        result["action"] = json!(action);
        if changed {
            result["counterDelta"] = super::event_join::event_activity_transition(
                &self.event,
                &after,
                event_bucket(&self.event, &self.before, &self.actor),
                event_bucket(&after, &snapshot, &self.actor),
                false,
            )
        }
        Ok(result)
    }
    pub async fn unpublish(
        &self,
        db: &Database,
        user: &Document,
    ) -> std::result::Result<Value, StatusCode> {
        if !self.admin
            || !event_member_allowed(db, "event.unpublish", &self.id, user)
                .await
                .map_err(|_| STORAGE)?
        {
            return Err(StatusCode::FORBIDDEN);
        }
        let changed = text(&self.event, "status") != "DR";
        let audience = if changed {
            self.lifecycle_audience(db, false)
                .await
                .map_err(|_| STORAGE)?
        } else {
            vec![]
        };
        let plan = LifecyclePlan {
            silent: !changed,
            available: false,
            attachment_reason: Some("unpublished"),
            notification_reason: Some("under-review"),
            audience,
        };
        self.save_lifecycle(db, plan, |_, _| doc! {"status":"DR"})
            .await?;
        if changed {
            self.update_chat_status(db, "DR")
                .await
                .map_err(|_| STORAGE)?;
        }
        self.publication_result(db, "unpublish", changed).await
    }
}

impl EventAction {
    pub async fn prepare_publication(
        &self,
        db: &Database,
        user: &Document,
        outbox: &impl myscoutee_base::domain::notifications::NotificationDelivery,
    ) -> std::result::Result<Option<Value>, StatusCode> {
        if !self.admin
            || !event_member_allowed(db, "event.publish", &self.id, user)
                .await
                .map_err(|_| STORAGE)?
        {
            return Err(StatusCode::FORBIDDEN);
        }
        if text(&self.event, "cancelledAtIso").is_empty() {
            return Ok(None);
        }
        if text(&self.event, "status") != "DR"
            || self.event.get_bool("cancellationRefundsComplete") != Ok(true)
        {
            return self
                .lifecycle_result(db, "publish", Some("event-cancellation-pending"), false)
                .await
                .map(Some);
        }
        self.retire_cancelled_participation(db, user, outbox)
            .await?;
        Ok(None)
    }
}

use crate::domain::events::document::activity_event::{
    has_leaderboard, is_tournament_stage, stage_status, tournament_current_stage,
};
use mongodb::bson::Bson;
use myscoutee_base::domain::accounts::count;

pub(super) fn first_tournament_stage(items: &[Bson]) -> Option<&Document> {
    // With no incoming capacity, group sizing alone cannot start a tournament.
    items
        .first()?
        .as_document()
        .filter(|s| is_tournament_stage(s) && (has_leaderboard(s) || count(s, "capacityMax") > 0))
}

fn publication_fields(row: &Document, now: &str, reopening: bool) -> Document {
    let mut fields = doc! {"status":"A"};
    if reopening {
        fields.extend(doc!{"cancelledAtIso":null,"cancelledByUserId":null,"cancellationSessionMode":null,"cancellationRefundsComplete":false,"refundEligibleUserIds":[]});
    }
    let mut stages = row.get_array("subEvents").cloned().unwrap_or_default();
    if first_tournament_stage(&stages).is_some_and(|s| stage_status(s) == "A")
        && let Some(s) = stages.first_mut().and_then(Bson::as_document_mut)
    {
        s.extend(doc!{"stageStatus":"RS","stageStatusReason":"awaiting-tournament-start","stageStatusUpdatedAt":now,"stageFinalizedAt":null,"stageFinalizedByUserId":null,"stageResultRevision":count(s,"stageResultRevision").clamp(0,i64::from(i32::MAX)) as i32});
    }
    fields.insert("currentStage", tournament_current_stage(&stages));
    fields.insert("subEvents", stages);
    fields
}

impl EventAction {
    pub async fn save_publication(
        &self,
        db: &Database,
        changed: bool,
    ) -> std::result::Result<(), StatusCode> {
        let mut plan = LifecyclePlan {
            silent: !changed,
            available: true,
            notification_reason: Some("modified"),
            ..Default::default()
        };
        if changed {
            let first_chat = join_has(&self.before, "acceptedMemberUserIds", &self.actor)
                && db
                    .collection::<Document>("chats")
                    .find_one(doc! {"ownerUserId":&self.actor,"id":&self.id})
                    .projection(doc! {"_id":1})
                    .await
                    .map_err(|_| STORAGE)?
                    .is_none();
            plan.audience = self
                .lifecycle_audience(db, first_chat)
                .await
                .map_err(|_| STORAGE)?;
        }
        let reopening = !text(&self.event, "cancelledAtIso").is_empty();
        self.persist_lifecycle(db, plan, |row, now| publication_fields(row, now, reopening))
            .await
    }
}

impl EventAction {
    pub async fn take_over(
        &self,
        db: &Database,
        user: &Document,
    ) -> std::result::Result<(), StatusCode> {
        use myscoutee_base::{common::distinct_ids, domain::accounts::profile_strings};
        if !event_member_allowed(db, "event.takeover", &self.id, user)
            .await
            .map_err(|_| STORAGE)?
        {
            return Err(StatusCode::FORBIDDEN);
        }
        // The service requires an accepted admin or creator even when the policy admits a manager.
        if !self.admin {
            return Ok(());
        }
        let admins = profile_strings(&self.before, "admins");
        self.save_lifecycle(db,LifecyclePlan{available:true,..Default::default()},|row,_|{
 if text(row,"status")!="UR"{return Document::new()}
 let status=match text(row,"statusBeforeSuppression"){s@("DR"|"T")=>s,_=>"A"};
 let ids=distinct_ids(admins.iter().map(String::as_str).chain(std::iter::once(text(row,"creatorUserId"))));
 doc!{"status":status,"statusBeforeSuppression":null,"trashedAtIso":null,"admins":ids}
 }).await
    }
}
