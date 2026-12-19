use super::service::email_privacy as owner;
use axum::Router;
use myscoutee_base::common::{
    bootstrap::{Databases, Error},
    transport::{Binding, PrivacyAction},
};
pub const PRIVACY: Binding = Binding {
    name: "email-privacy",
    credential: "COMMAND_TOKEN",
};
pub const PURGE_DELIVERY_DATA: PrivacyAction = PrivacyAction {
    binding: PRIVACY,
    path: "/_internal/v1/email/email-privacy/purge-delivery-data",
    operation: "purge-delivery-data",
};
pub const ANONYMIZE_AUTHORS: PrivacyAction = PrivacyAction {
    binding: PRIVACY,
    path: "/_internal/v1/email/email-privacy/anonymize-authors",
    operation: "anonymize-authors",
};
pub fn routes(db: &Databases) -> Result<Router, Error> {
    Ok(Router::new()
        .merge(PURGE_DELIVERY_DATA.routes(db, |db, _, user| async move {
            owner::purge_delivery_data(&db, &user).await?;
            Ok(())
        })?)
        .merge(ANONYMIZE_AUTHORS.routes(db, |db, _, user| async move {
            owner::anonymize_authors(&db, &user).await?;
            Ok(())
        })?))
}
