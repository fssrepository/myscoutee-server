use myscoutee_base::common::{
    bootstrap::{Databases, Error},
    transport::{Binding, PrivacyAction},
};
pub mod owned;
use super::service::event_privacy as owner;
use axum::Router;
pub const PRIVACY: Binding = Binding {
    name: "event-privacy",
    credential: "COMMAND_TOKEN",
};
pub const ANONYMIZE_TICKET_AUDIT: PrivacyAction = PrivacyAction {
    binding: PRIVACY,
    path: "/_internal/v1/events/event-privacy/anonymize-ticket-audit",
    operation: "anonymize-ticket-audit",
};
pub const PURGE_FEEDBACK: PrivacyAction = PrivacyAction {
    binding: PRIVACY,
    path: "/_internal/v1/events/event-privacy/purge-feedback",
    operation: "purge-feedback",
};
pub const PURGE_LEADERBOARD: PrivacyAction = PrivacyAction {
    binding: PRIVACY,
    path: "/_internal/v1/events/event-privacy/purge-leaderboard",
    operation: "purge-leaderboard",
};
pub const ANONYMIZE_SCHEDULER_MARKERS: PrivacyAction = PrivacyAction {
    binding: PRIVACY,
    path: "/_internal/v1/events/event-privacy/anonymize-scheduler-markers",
    operation: "anonymize-scheduler-markers",
};
pub const PURGE_ACTIVITY_MEMBERSHIPS: PrivacyAction = PrivacyAction {
    binding: PRIVACY,
    path: "/_internal/v1/events/event-privacy/purge-activity-memberships",
    operation: "purge-activity-memberships",
};
pub const PURGE_MANAGED_EVENT_ADMIN_REFERENCES: PrivacyAction = PrivacyAction {
    binding: PRIVACY,
    path: "/_internal/v1/events/event-privacy/purge-managed-event-admin-references",
    operation: "purge-managed-event-admin-references",
};
pub fn routes(db: &Databases) -> Result<Router, Error> {
    Ok(owned::routes(db)?
        .merge(ANONYMIZE_TICKET_AUDIT.routes(db, |db, _, user| async move {
            owner::anonymize_ticket_audit(&db, &user).await?;
            Ok(())
        })?)
        .merge(PURGE_LEADERBOARD.routes(db, |db, _, user| async move {
            owner::purge_leaderboard(&db, &user).await?;
            Ok(())
        })?)
        .merge(
            ANONYMIZE_SCHEDULER_MARKERS.routes(db, |db, _, user| async move {
                owner::anonymize_scheduler_markers(&db, &user).await?;
                Ok(())
            })?,
        )
        .merge(
            PURGE_ACTIVITY_MEMBERSHIPS.routes(db, |db, _, user| async move {
                owner::purge_member(&db, &user).await?;
                Ok(())
            })?,
        )
        .merge(
            PURGE_MANAGED_EVENT_ADMIN_REFERENCES.routes(db, |db, _, user| async move {
                owner::purge_managed_admins(&db, &user).await?;
                Ok(())
            })?,
        ))
}
pub mod checkout_memberships;
