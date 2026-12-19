use super::service::affinity_privacy as owner;
use axum::Router;
use myscoutee_base::common::{
    bootstrap::{Databases, Error},
    transport::{Binding, PrivacyAction},
};
pub const PRIVACY: Binding = Binding {
    name: "affinity-privacy",
    credential: "COMMAND_TOKEN",
};
pub const PURGE_RATINGS: PrivacyAction = PrivacyAction {
    binding: PRIVACY,
    path: "/_internal/v1/affinity/affinity-privacy/purge-ratings",
    operation: "purge-ratings",
};
pub const PURGE_EDGES: PrivacyAction = PrivacyAction {
    binding: PRIVACY,
    path: "/_internal/v1/affinity/affinity-privacy/purge-edges",
    operation: "purge-edges",
};
pub const PURGE_TASKS: PrivacyAction = PrivacyAction {
    binding: PRIVACY,
    path: "/_internal/v1/affinity/affinity-privacy/purge-tasks",
    operation: "purge-tasks",
};
pub const ANONYMIZE_AUTHORS: PrivacyAction = PrivacyAction {
    binding: PRIVACY,
    path: "/_internal/v1/affinity/affinity-privacy/anonymize-authors",
    operation: "anonymize-authors",
};
pub fn routes(db: &Databases) -> Result<Router, Error> {
    Ok(Router::new()
        .merge(PURGE_RATINGS.routes(db, |db, _, user| async move {
            owner::purge_ratings(&db, &user).await?;
            Ok(())
        })?)
        .merge(PURGE_EDGES.routes(db, |db, _, user| async move {
            owner::purge_edges(&db, &user).await?;
            Ok(())
        })?)
        .merge(PURGE_TASKS.routes(db, |db, _, user| async move {
            owner::purge_tasks(&db, &user).await?;
            Ok(())
        })?)
        .merge(ANONYMIZE_AUTHORS.routes(db, |db, _, user| async move {
            owner::anonymize_authors(&db, &user).await?;
            Ok(())
        })?))
}
