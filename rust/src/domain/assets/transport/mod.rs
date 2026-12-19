use myscoutee_base::common::{
    bootstrap::{Databases, Error},
    transport::{Binding, PrivacyAction},
};
pub mod owned;
use super::service::asset_privacy as owner;
use axum::Router;
pub const PRIVACY: Binding = Binding {
    name: "asset-privacy",
    credential: "COMMAND_TOKEN",
};
pub const PURGE_REMAINING_ASSET_REQUESTS: PrivacyAction = PrivacyAction {
    binding: PRIVACY,
    path: "/_internal/v1/assets/asset-privacy/purge-remaining-asset-requests",
    operation: "purge-remaining-asset-requests",
};
pub fn routes(db: &Databases) -> Result<Router, Error> {
    Ok(
        owned::routes(db)?.merge(PURGE_REMAINING_ASSET_REQUESTS.routes(
            db,
            |db, _, user| async move {
                owner::purge_requests(&db, &user).await?;
                Ok(())
            },
        )?),
    )
}
