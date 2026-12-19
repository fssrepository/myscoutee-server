use super::service::content_privacy as owner;
use axum::Router;
use myscoutee_base::common::{
    bootstrap::{Databases, Error},
    transport::{Binding, PrivacyAction},
};
pub const PRIVACY: Binding = Binding {
    name: "content-privacy",
    credential: "COMMAND_TOKEN",
};
pub const PURGE_FEEDBACK: PrivacyAction = PrivacyAction {
    binding: PRIVACY,
    path: "/_internal/v1/content/content-privacy/purge-feedback",
    operation: "purge-feedback",
};
pub const PURGE_REPORTS: PrivacyAction = PrivacyAction {
    binding: PRIVACY,
    path: "/_internal/v1/content/content-privacy/purge-reports",
    operation: "purge-reports",
};
pub const PURGE_FEED_VIEWS: PrivacyAction = PrivacyAction {
    binding: PRIVACY,
    path: "/_internal/v1/content/content-privacy/purge-feed-views",
    operation: "purge-feed-views",
};
pub const PURGE_SHARE_TOKENS: PrivacyAction = PrivacyAction {
    binding: PRIVACY,
    path: "/_internal/v1/content/content-privacy/purge-share-tokens",
    operation: "purge-share-tokens",
};
pub const PURGE_IDEA_POSTS: PrivacyAction = PrivacyAction {
    binding: PRIVACY,
    path: "/_internal/v1/content/content-privacy/purge-idea-posts",
    operation: "purge-idea-posts",
};
pub fn routes(db: &Databases) -> Result<Router, Error> {
    let store = myscoutee_base::domain::media::S3Store::from_env()?.map(std::sync::Arc::new);
    Ok(Router::new()
        .merge(PURGE_FEEDBACK.routes(db, |db, _, user| async move {
            owner::purge_feedback(&db, &user).await?;
            Ok(())
        })?)
        .merge(PURGE_REPORTS.routes(db, |db, _, user| async move {
            owner::purge_reports(&db, &user).await?;
            Ok(())
        })?)
        .merge(PURGE_FEED_VIEWS.routes(db, |db, _, user| async move {
            owner::purge_feed_views(&db, &user).await?;
            Ok(())
        })?)
        .merge(PURGE_SHARE_TOKENS.routes(db, |db, _, user| async move {
            owner::purge_share_tokens(&db, &user).await?;
            Ok(())
        })?)
        .merge(PURGE_IDEA_POSTS.routes(db, move |db, demo, user| {
            let store = store.clone();
            async move {
                owner::purge_idea_posts(
                    &db,
                    &user,
                    store
                        .as_deref()
                        .map(|store| myscoutee_base::domain::media::Storage {
                            store,
                            demo,
                            operator: false,
                        }),
                )
                .await
            }
        })?))
}
