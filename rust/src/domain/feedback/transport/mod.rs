use super::service::feedback_privacy as owner;
use axum::Router;
use myscoutee_base::common::{
    bootstrap::{Databases, Error},
    transport::{Binding, PrivacyAction},
};
pub const PRIVACY: Binding = Binding {
    name: "feedback-privacy",
    credential: "COMMAND_TOKEN",
};
pub const PURGE_FEEDBACK: PrivacyAction = PrivacyAction {
    binding: PRIVACY,
    path: "/_internal/v1/feedback/feedback-privacy/purge-feedback",
    operation: "purge-feedback",
};
pub fn routes(db: &Databases) -> Result<Router, Error> {
    Ok(
        Router::new().merge(PURGE_FEEDBACK.routes(db, |db, _, user| async move {
            owner::purge_feedback(&db, &user).await?;
            Ok(())
        })?),
    )
}
