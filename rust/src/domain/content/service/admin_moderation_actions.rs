use crate::domain::{
    accounts::service::profile_moderation,
    administration::{
        dto::admin_dtos::AdminActionRequest, service::administrative_actor::Administrator,
    },
    chat::service::support_conversation::send_admin_support_message,
    platform::service::job_group_scope::job_group,
};
use axum::http::StatusCode;
use mongodb::bson::{Document, doc};
use myscoutee_base::{
    common::{first_non_blank, iso, mongo_id},
    domain::{
        accounts::{
            AccountLogin, auth::Authenticated, service::profile_status_work::StatusObserver,
        },
        administration::{AdminTelemetryEvent, service::admin_telemetry},
        chat::{
            controller::chats::ChatState,
            mapper::chat::{nullable, text},
        },
        notifications::{NotificationDelivery, NotificationIntent},
    },
};
use std::collections::BTreeMap;

const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;

#[derive(Clone, Copy)]
pub enum Action {
    Warn,
    Block,
    Unblock,
    Report,
    Feedback,
}

pub struct ModerationActions<'a> {
    pub login: &'a AccountLogin,
    pub session: &'a Authenticated,
    pub actor: &'a Administrator,
    pub chats: &'a ChatState,
    pub observer: &'a StatusObserver,
}

impl ModerationActions<'_> {
    async fn record(&self, key: &str, id: &str) {
        admin_telemetry::record(
            &self.session.redis,
            self.session.demo,
            self.actor.group.as_deref(),
            AdminTelemetryEvent {
                event_key: key.into(),
                domain: "moderation".into(),
                entity_id: id.into(),
                actor_user_id: self.actor.user.id.clone(),
                ..Default::default()
            },
        )
        .await;
    }

    async fn user(&self, id: &str) -> Result<Document, StatusCode> {
        Ok(self
            .session
            .db
            .collection::<Document>("users")
            .find_one(doc! {"userId":id})
            .await
            .map_err(|_| STORAGE)?
            .unwrap_or_else(|| doc! {"userId":id}))
    }
    async fn require_scope(&self, user: &Document) -> Result<(), StatusCode> {
        let base = job_group(&self.session.db, user)
            .await
            .map_err(|_| STORAGE)?;
        if base == self.actor.group.as_deref() {
            Ok(())
        } else {
            Err(StatusCode::NOT_FOUND)
        }
    }
    async fn item(&self, collection: &str, id: &str) -> Result<Document, StatusCode> {
        if id.is_empty() {
            return Err(StatusCode::BAD_REQUEST);
        }
        self.session
            .db
            .collection::<Document>(collection)
            .find_one(doc! {"_id":mongo_id::value(id)})
            .await
            .map_err(|_| STORAGE)?
            .ok_or(StatusCode::NOT_FOUND)
    }
    fn notice(&self, message: &str) -> Document {
        let u = &self.actor.user;
        doc! {"adminUserId":&u.id,"adminName":&u.name,"adminInitials":&u.initials,"text":message}
    }
    async fn support(
        &self,
        target: &Document,
        notice: &Document,
        status: &str,
    ) -> Result<(), StatusCode> {
        let a = self.session;
        let chats = self
            .chats
            .clone()
            .for_profile(&a.db, &a.redis, a.demo, target);
        send_admin_support_message(&chats, target, notice, status).await?;
        Ok(())
    }
    pub async fn apply(
        &self,
        action: Action,
        id: &str,
        request: AdminActionRequest,
    ) -> Result<(), StatusCode> {
        let id = id.trim();
        if matches!(action, Action::Report | Action::Feedback) {
            return self
                .resolve(
                    matches!(action, Action::Feedback),
                    id,
                    request.resolved.unwrap_or(true),
                )
                .await;
        }
        let reports = self.session.db.collection::<Document>("userReports");
        if !matches!(action, Action::Unblock)
            && (id.is_empty()
                || reports
                    .find_one(doc! {"targetUserId":id})
                    .projection(doc! {"_id":1})
                    .await
                    .map_err(|_| STORAGE)?
                    .is_none())
        {
            return Err(StatusCode::FORBIDDEN);
        }
        let target = self.user(id).await?;
        let message = request.message.as_deref().map(str::trim).and_then(nullable);
        if matches!(action, Action::Warn) {
            let report = if let Some(key) = request
                .report_id
                .as_deref()
                .map(str::trim)
                .and_then(nullable)
            {
                let report = self.item("userReports", key).await?;
                if text(&report, "targetUserId") != id {
                    return Err(StatusCode::BAD_REQUEST);
                }
                self.require_scope(&self.user(text(&report, "userId")).await?)
                    .await?;
                Some(report)
            } else {
                self.require_scope(&target).await?;
                None
            };
            let notice =
                self.notice(message.unwrap_or(
                    "Please update the reported behavior before your account is blocked.",
                ));
            self.support(&target, &notice, "warned").await?;
            if let Some(report) = report {
                let now = iso(time::OffsetDateTime::now_utc());
                let admin = &self.actor.user.id;
                let fields = doc! {"warnedAtIso":&now,"warnedByAdminUserId":admin,"updatedDate":&now,"updatedUser":admin};
                let saved = reports
                    .update_one(
                        doc! {"_id":report.get("_id"),"targetUserId":id},
                        doc! {"$set":fields},
                    )
                    .await
                    .map_err(|_| STORAGE)?;
                if saved.matched_count == 0 {
                    return Err(StatusCode::NOT_FOUND);
                }
            }
            self.record("admin.user.warned", id).await;
            return Ok(());
        }
        if !target.contains_key("_id") {
            return Err(StatusCode::NOT_FOUND);
        }
        self.require_scope(&target).await?;
        let block = matches!(action, Action::Block);
        let notice=block.then(||self.notice(message.unwrap_or("Your account has been blocked after moderation review. You can reply here to contact MyScoutee support and ask for a review.")));
        let changed =
            profile_moderation::moderate(self.session, &target, block, notice, self.observer)
                .await?;
        if !block || changed {
            self.record(
                if block {
                    "admin.user.blocked"
                } else {
                    "admin.user.unblocked"
                },
                id,
            )
            .await;
        }
        Ok(())
    }

    async fn resolve(&self, feedback: bool, id: &str, resolved: bool) -> Result<(), StatusCode> {
        let (collection, kind) = if feedback {
            ("userFeedback", "feedback")
        } else {
            ("userReports", "report")
        };
        let item = self.item(collection, id).await?;
        let user_id = text(&item, "userId");
        let user = self.user(user_id).await?;
        self.require_scope(&user).await?;
        let now = iso(time::OffsetDateTime::now_utc());
        let admin = &self.actor.user.id;
        let mut fields = doc! {"updatedDate":&now,"updatedUser":admin};
        let mut update = Document::new();
        let label = if resolved {
            fields.insert("resolvedAtIso", &now);
            fields.insert("resolvedByAdminUserId", admin);
            "resolved"
        } else {
            update.insert("$unset", doc! {"resolvedAtIso":1,"resolvedByAdminUserId":1});
            "unresolved"
        };
        update.insert("$set", fields);
        // Only the first transition to resolved sends a notification.
        let previous = self
            .session
            .db
            .collection::<Document>(collection)
            .find_one_and_update(
                doc! {"_id":item.get("_id"),"userId":item.get("userId")},
                update,
            )
            .await
            .map_err(|_| STORAGE)?
            .ok_or(StatusCode::NOT_FOUND)?;
        if resolved && text(&previous, "resolvedAtIso").is_empty() {
            if feedback {
                self.feedback_resolved(id, user_id, text(&previous, "subject"))
                    .await?;
            } else {
                let about = nullable(text(&previous, "handle"))
                    .map(|h| format!(" about {h}"))
                    .unwrap_or_default();
                let message = format!(
                    "Your report{about} has been reviewed by MyScoutee moderation. Thank you for helping keep MyScoutee safe."
                );
                self.support(&user, &self.notice(&message), "solved")
                    .await?;
            }
        }
        self.record(&format!("admin.{kind}.{label}"), id).await;
        Ok(())
    }

    async fn feedback_resolved(
        &self,
        id: &str,
        target: &str,
        subject: &str,
    ) -> Result<(), StatusCode> {
        if target.is_empty() {
            return Ok(());
        }
        let admin = &self.actor.user;
        let mut payload: BTreeMap<String, String> = BTreeMap::from([
            ("feedbackId".into(), id.into()),
            ("senderUserId".into(), admin.id.clone()),
            ("senderName".into(), admin.name.clone()),
            ("notification_tone".into(), "success".into()),
            (
                "notification_status_badge_fallback".into(),
                "Resolved".into(),
            ),
            ("notification_status_badge_tone".into(), "success".into()),
        ]);
        let mut suffix = String::new();
        if !subject.is_empty() {
            payload.insert("feedbackSubject".into(), subject.into());
            suffix = format!(" \"{subject}\"");
        }
        let icon = first_non_blank(admin.images.iter().map(String::as_str));
        if let Some(url) = icon {
            payload.insert("senderAvatarUrl".into(), url.into());
        }
        self.login.roles(self.session.demo).outbox.enqueue(&NotificationIntent{
   r#type:"feedback-resolved".into(),entity_type:"feedback".into(),entity_id:id.into(),
   recipient_scope:"feedback-submitters".into(),recipient_user_ids:vec![target.into()],
   title:nullable(subject).unwrap_or("Feedback").into(),
   body:format!("Your feedback{suffix} has been reviewed by MyScoutee. Thank you for helping improve the app."),
   click_url:"/game".into(),icon_url:icon.unwrap_or_default().into(),badge_url:"/assets/logo/heart.webp".into(),
   tag:format!("feedback-resolved-{id}"),payload,created_user:admin.id.clone(),
  }).await.map_err(|_|STORAGE)?;
        Ok(())
    }
}
