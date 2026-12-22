use super::service::payment_privacy as owner;
use axum::Router;
use myscoutee_base::common::{
    bootstrap::{Databases, Error},
    transport::{Binding, PrivacyAction},
};
pub const PRIVACY: Binding = Binding {
    name: "payment-privacy",
    credential: "COMMAND_TOKEN",
};
pub const PURGE_PAYER_RECORDS: PrivacyAction = PrivacyAction {
    binding: PRIVACY,
    path: "/_internal/v1/payments/payment-privacy/purge-payer-records",
    operation: "purge-payer-records",
};
pub fn routes(db: &Databases) -> Result<Router, Error> {
    Ok(
        Router::new().merge(PURGE_PAYER_RECORDS.routes(db, |db, _, user| async move {
            owner::purge_payer_records(&db, &user).await?;
            Ok(())
        })?),
    )
}
pub mod cancellations;
