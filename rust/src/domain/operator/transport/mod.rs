use super::service::operator_global_identity as owner;
use axum::Router;
use myscoutee_base::common::{
    bootstrap::{Databases, Error},
    transport::{Binding, PrivacyAction},
};
pub const PRIVACY: Binding = Binding {
    name: "global-identity-privacy",
    credential: "COMMAND_TOKEN",
};
pub const PREPARE_PURGE_UNLINK: PrivacyAction = PrivacyAction {
    binding: PRIVACY,
    path: "/_internal/v1/operator/global-identity-privacy/prepare-purge-unlink",
    operation: "prepare-purge-unlink",
};
pub fn routes(db: &Databases) -> Result<Router, Error> {
    Ok(Router::new().merge(
        PREPARE_PURGE_UNLINK.routes(db, |db, demo, user| async move {
            owner::prepare_purge_unlink(&db, &user, demo).await?;
            Ok(())
        })?,
    ))
}
