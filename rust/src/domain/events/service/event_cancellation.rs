use super::{
    activities_members::text,
    event_job_queries::event_workspace_criteria,
    event_join::{
        event_bucket, event_counter_delta, join_event_record, join_has, join_result, join_snapshot,
    },
    event_ownership::stored_status,
    event_participation_ticket::reconcile_participation,
    event_slot_read_model::refresh_event_slots,
};
use crate::domain::{
    access::security::member_policy_facts::event_member_allowed,
    affinity::service::affinity_recompute_task::event_changed,
    email::service::scheduled_message_task::suspend_event_stage_reminders,
};
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
    error::{Error, Result},
};
use myscoutee_base::common::iso;
use myscoutee_base::{
    common::distinct_ids,
    domain::{
        accounts::profile_strings,
        notifications::{NotificationDelivery, NotificationIntent, Outbox},
    },
};
use serde_json::{Value, json};
use time::OffsetDateTime;

pub async fn cancellation_events(
    db: &Database,
    group: Option<&str>,
) -> Result<(Vec<Document>, Vec<Document>)> {
    let scope = event_workspace_criteria(db, group).await?;
    let events = db.collection::<Document>("events");
    let load = |mut filter: Document| {
        filter.insert("workspaceGroupId", &scope);
        events.find(filter).limit(10).projection(doc!{"sourceId":1,"title":1,"cancelledAtIso":1,"cancelledByUserId":1,"cancellationSessionMode":1,"paidTermsChangedAtIso":1,"paidTermsChangedBy":1,"acceptedMemberUserIds":1,"pendingMemberUserIds":1,"invitedMemberUserIds":1,"pendingRequestMemberUserIds":1})
    };
    let cancelled = load(doc! {"cancelledAtIso":{"$ne":null},"cancellationRefundsComplete":false})
        .await?
        .try_collect()
        .await?;
    let changed = load(doc! {"paidTermsRefundsPending":true})
        .await?
        .try_collect()
        .await?;
    Ok((cancelled, changed))
}
pub async fn notify_cancellation(
    outbox: &impl NotificationDelivery,
    id: &str,
    title: &str,
    users: &[String],
    kind: &str,
    revision: &str,
    actor: &str,
) -> Result<()> {
    let audience = distinct_ids(
        users
            .iter()
            .map(String::as_str)
            .filter(|u| kind == "event-booking-cancelled" || *u != actor),
    );
    if audience.is_empty() {
        return Ok(());
    }
    let tag = format!("{kind}:{id}:{revision}");
    outbox
        .enqueue_once(
            &tag,
            &NotificationIntent {
                r#type: kind.into(),
                entity_type: "event".into(),
                entity_id: id.into(),
                recipient_scope: "event-participant".into(),
                recipient_user_ids: audience,
                title: title.into(),
                body: "Event booking updated.".into(),
                click_url: "/game".into(),
                icon_url: "/assets/logo/heart.webp".into(),
                badge_url: "/assets/logo/heart.webp".into(),
                tag: tag.clone(),
                created_user: actor.into(),
                payload: [
                    ("sourceId".into(), id.to_owned()),
                    ("eventId".into(), id.to_owned()),
                    (
                        "notification_title_key".into(),
                        format!("notification.kind.{kind}.title"),
                    ),
                    (
                        "notification_message_key".into(),
                        format!("notification.kind.{kind}.message"),
                    ),
                ]
                .into_iter()
                .collect(),
                ..Default::default()
            },
        )
        .await
        .map_err(|e| Error::custom(e.to_string()))?;
    Ok(())
}
pub async fn refresh_refund_eligibility(db: &Database, id: &str, users: &[String]) -> Result<()> {
    db.collection::<Document>("events")
        .update_many(
            doc! {"sourceId":id},
            doc! {"$set":{"refundEligibleUserIds":users.to_vec()}},
        )
        .await?;
    Ok(())
}
pub async fn finish_cancellation(
    outbox: &Outbox<'_>,
    event: &Document,
    paid: Vec<String>,
    complete: bool,
) -> Result<()> {
    let id = text(event, "sourceId");
    let stamp = text(event, "cancelledAtIso");
    let audience: Vec<_> = [
        "acceptedMemberUserIds",
        "pendingMemberUserIds",
        "invitedMemberUserIds",
        "pendingRequestMemberUserIds",
    ]
    .into_iter()
    .flat_map(|key| profile_strings(event, key))
    .chain(paid)
    .collect();
    notify_cancellation(
        outbox,
        id,
        event.get_str("title").unwrap_or("Event"),
        &audience,
        "event-cancelled",
        stamp,
        text(event, "cancelledByUserId"),
    )
    .await?;
    if complete {
        reconcile_participation(outbox.db, id, None).await?;
        outbox
            .db
            .collection::<Document>("events")
            .update_many(
                doc! {"sourceId":id,"cancelledAtIso":stamp},
                doc! {"$set":{"cancellationRefundsComplete":true,"refundEligibleUserIds":[]}},
            )
            .await?;
    }
    Ok(())
}
pub async fn finish_changed_terms(
    outbox: &Outbox<'_>,
    event: &Document,
    eligible: Vec<String>,
) -> Result<()> {
    let id = text(event, "sourceId");
    let stamp = text(event, "paidTermsChangedAtIso");
    refresh_refund_eligibility(outbox.db, id, &eligible).await?;
    notify_cancellation(
        outbox,
        id,
        event.get_str("title").unwrap_or("Event"),
        &eligible,
        "event-paid-terms-changed",
        stamp,
        text(event, "paidTermsChangedBy"),
    )
    .await?;
    outbox
        .db
        .collection::<Document>("events")
        .update_many(
            doc! {"sourceId":id,"paidTermsChangedAtIso":stamp},
            doc! {"$set":{"paidTermsRefundsProjectedAtIso":stamp,"paidTermsRefundsPending":false}},
        )
        .await?;
    Ok(())
}

pub struct EventAction {
    pub event: Document,
    pub before: Document,
    pub id: String,
    pub actor: String,
    pub admin: bool,
}
type ActionResult<T> = std::result::Result<T, StatusCode>;
fn unavailable(_: Error) -> StatusCode {
    StatusCode::SERVICE_UNAVAILABLE
}

impl EventAction {
    pub async fn prepare(db: &Database, user: &Document, id: &str) -> ActionResult<Option<Self>> {
        let uid = text(user, "userId");
        if uid.is_empty() || id.is_empty() {
            return Ok(None);
        }
        let Some(event) = join_event_record(db, id, false).await? else {
            return Ok(None);
        };
        if event.get_str("workspaceGroupId").ok() != user.get_str("workspaceGroupId").ok() {
            return Ok(None);
        }
        let before = join_snapshot(db, id).await?;
        let admin = text(&event, "creatorUserId") == uid || join_has(&before, "admins", uid);
        Ok(Some(Self {
            event,
            before,
            id: id.into(),
            actor: uid.into(),
            admin,
        }))
    }

    pub async fn lifecycle_result(
        &self,
        db: &Database,
        action: &str,
        reason: Option<&str>,
        changed: bool,
    ) -> ActionResult<Value> {
        let event = join_event_record(db, &self.id, false)
            .await?
            .unwrap_or_default();
        let snapshot = join_snapshot(db, &self.id).await?;
        let mut result = join_result(
            &event,
            &snapshot,
            &self.id,
            "",
            &stored_status(&event).to_ascii_lowercase(),
            "",
            "",
            changed,
        );
        result["action"] = json!(action);
        result["reason"] = json!(reason);
        Ok(result)
    }

    // A retry must preserve the initial cancellation and any completed refunds.
    pub async fn cancel_as_organizer(
        &self,
        db: &Database,
        user: &Document,
        demo: bool,
    ) -> ActionResult<Option<Value>> {
        if !self.admin
            || !event_member_allowed(db, "event.delete", &self.id, user)
                .await
                .map_err(unavailable)?
        {
            return Ok(None);
        }
        let mode = if demo { "DEMO" } else { "REAL" };
        let now = iso(OffsetDateTime::now_utc());
        let filter =
            doc! {"sourceId":&self.id,"workspaceGroupId":self.event.get("workspaceGroupId")};
        let first = doc! {"$eq":[{"$ifNull":["$cancelledAtIso",""]},""]};
        let fields = doc! {"cancellationSessionMode":mode,"cancelledAtIso":{"$cond":[&first,&now,"$cancelledAtIso"]},
        "cancelledByUserId":{"$cond":[&first,{"$literal":&self.actor},"$cancelledByUserId"]},
        "cancellationRefundsComplete":{"$cond":[&first,false,"$cancellationRefundsComplete"]},
        "updatedUser":{"$literal":&self.actor},"updatedDate":&now,"admins":{"$literal":self.before.get("admins")}};
        db.collection::<Document>("events")
            .update_many(filter, vec![doc! {"$set":fields}])
            .await
            .map_err(unavailable)?;
        event_changed(db, &self.id, &self.actor)
            .await
            .map_err(unavailable)?;
        if self.event.get_bool("generated") != Ok(true) {
            suspend_event_stage_reminders(db, &self.id, &self.actor, &now)
                .await
                .map_err(unavailable)?;
        }
        let reason = (!text(&self.event, "cancelledAtIso").is_empty()).then_some("already-applied");
        self.lifecycle_result(db, "cancel", reason, true)
            .await
            .map(Some)
    }

    pub fn can_clear_reservation(&self) -> bool {
        event_bucket(&self.event, &self.before, &self.actor).is_empty()
    }

    pub async fn leave_result(
        &self,
        db: &Database,
        slot: &str,
        session: &str,
        changed: bool,
        cancel: bool,
    ) -> ActionResult<Value> {
        if changed || self.can_clear_reservation() {
            refresh_event_slots(db, &self.id)
                .await
                .map_err(unavailable)?
        }
        if !changed && cancel {
            return self.lifecycle_result(db, "cancel", None, true).await;
        }
        let event = join_event_record(db, &self.id, false)
            .await?
            .unwrap_or_default();
        let snapshot = join_snapshot(db, &self.id).await?;
        let mut result = join_result(
            &event, &snapshot, &self.id, slot, "trashed", "", session, changed,
        );
        result["action"] = json!("leave");
        if !changed {
            if self.can_clear_reservation() {
                result["reason"] = json!("already-applied");
            } else {
                result["membershipStatus"] = json!("unchanged");
                result["reason"] = json!("leave-not-allowed");
            }
            return Ok(result);
        }
        result["counterDelta"] = event_counter_delta(
            &self.event,
            event_bucket(&self.event, &self.before, &self.actor),
            "trash",
        );
        Ok(result)
    }
}
