use crate::domain::{
    assets::service::asset_privacy as assets, events::service::event_privacy as events,
    platform::service::job_group_scope::workspace_base_ids,
};
use mongodb::Database;
use myscoutee_base::{
    common::{bootstrap::Error, delete_by_any_field},
    domain::accounts::service::{
        deleted_account_purge::{ProductPurge, PurgeContext, PurgeScope},
        home_user_profile::count,
    },
};

#[derive(Default)]
pub struct AccountPurge {
    #[cfg(feature = "transport")]
    pub(super) clients: Option<
        std::collections::HashMap<
            &'static str,
            std::sync::Arc<myscoutee_base::common::transport::Client>,
        >,
    >,
}

#[cfg(feature = "transport")]
impl AccountPurge {
    pub fn remote() -> Result<Self, Error> {
        let mut clients = std::collections::HashMap::new();
        for binding in [
            crate::domain::assets::transport::owned::OWNERSHIP,
            crate::domain::affinity::transport::PRIVACY,
            crate::domain::content::transport::PRIVACY,
            crate::domain::payments::transport::PRIVACY,
            crate::domain::email::transport::PRIVACY,
            crate::domain::events::transport::PRIVACY,
            crate::domain::assets::transport::PRIVACY,
            crate::domain::operator::transport::PRIVACY,
        ] {
            clients.insert(binding.name, binding.client()?);
        }
        Ok(Self {
            clients: Some(clients),
        })
    }
    async fn run(
        &self,
        pc: &PurgeContext,
        action: myscoutee_base::common::transport::PrivacyAction,
    ) -> Result<(), Error> {
        let client = self
            .clients
            .as_ref()
            .and_then(|c| c.get(action.binding.name))
            .ok_or("missing privacy owner")?;
        action
            .run(
                client.for_mode(pc.demo),
                pc.group.as_deref(),
                &pc.job.user_id,
            )
            .await
    }
}

// A distributed step must stop on owner failure. The local future is only
// constructed when running the monolith.
macro_rules! purge {
    ($owner:expr,$pc:expr,$domain:ident,$action:ident,$local:expr) => {{
        #[cfg(feature = "transport")]
        if $owner.clients.is_some() {
            $owner
                .run($pc, crate::domain::$domain::transport::$action)
                .await?;
        } else {
            $local.await?;
        }
        #[cfg(not(feature = "transport"))]
        $local.await?;
    }};
}

impl ProductPurge for AccountPurge {
    async fn scope(&self, db: &Database, group: Option<&str>) -> Result<PurgeScope, Error> {
        let workspaces = workspace_base_ids(db).await?;
        let jobs =
            crate::common::config::platform_parameters::parameters(db, group, "jobs").await?;
        let days = if jobs
            .get("accountPurgeWindowDays")
            .is_some_and(|v| !matches!(v, mongodb::bson::Bson::Null))
        {
            count(&jobs, "accountPurgeWindowDays").clamp(1, 365) as i32
        } else {
            30
        };
        Ok(PurgeScope { workspaces, days })
    }

    async fn before_chat(&self, pc: &mut PurgeContext) -> Result<(), Error> {
        pc.mark("owned-events").await?;
        #[cfg(feature = "transport")]
        let remote = self.clients.is_some();
        #[cfg(not(feature = "transport"))]
        let remote = false;
        if remote {
            #[cfg(feature = "transport")]
            self.purge_owned(pc).await?;
        } else {
            events::purge_owned_events(pc).await?;
            pc.mark("owned-assets").await?;
            let ids = assets::purge_owned_media(pc).await?;
            events::purge_memberships(&pc.db, "asset", &pc.job.owned_asset_ids).await?;
            assets::delete_owned_records(&pc.db, &pc.job.user_id, ids).await?;
        }
        pc.mark("memberships").await?;
        purge!(
            self,
            pc,
            events,
            PURGE_ACTIVITY_MEMBERSHIPS,
            crate::domain::events::service::event_privacy::purge_member(&pc.db, &pc.job.user_id)
        );
        purge!(
            self,
            pc,
            events,
            PURGE_MANAGED_EVENT_ADMIN_REFERENCES,
            crate::domain::events::service::event_privacy::purge_managed_admins(
                &pc.db,
                &pc.job.user_id
            )
        );
        pc.mark("asset-requests").await?;
        purge!(
            self,
            pc,
            assets,
            PURGE_REMAINING_ASSET_REQUESTS,
            crate::domain::assets::service::asset_privacy::purge_requests(&pc.db, &pc.job.user_id)
        );
        pc.mark("activity-resources").await?;
        if remote {
            #[cfg(feature = "transport")]
            self.purge_resources(pc).await?;
        } else {
            events::purge_activity_resources(
                &pc.db,
                &pc.job.user_id,
                &pc.job.owned_event_ids,
                &pc.job.owned_asset_ids,
            )
            .await?;
        }
        pc.mark("idea-posts").await?;
        purge!(
            self,
            pc,
            content,
            PURGE_IDEA_POSTS,
            crate::domain::content::service::content_privacy::purge_idea_posts(
                &pc.db,
                &pc.job.user_id,
                pc.storage()
            )
        );
        Ok(())
    }
    async fn references(&self, pc: &mut PurgeContext) -> Result<(), Error> {
        let db = &pc.db;
        let user = &pc.job.user_id;
        delete_by_any_field(db, "contactAccessOperations", user, &["actor", "target"]).await?;
        purge!(
            self,
            pc,
            affinity,
            PURGE_RATINGS,
            crate::domain::affinity::service::affinity_privacy::purge_ratings(
                &pc.db,
                &pc.job.user_id
            )
        );
        purge!(
            self,
            pc,
            affinity,
            PURGE_EDGES,
            crate::domain::affinity::service::affinity_privacy::purge_edges(
                &pc.db,
                &pc.job.user_id
            )
        );
        delete_by_any_field(db, "userFriendships", user, &["leftUserId", "rightUserId"]).await?;
        delete_by_any_field(db, "userExperienceProfiles", user, &["userId"]).await?;
        delete_by_any_field(
            db,
            "userFilterPreferences",
            user,
            &["userId", "createdUser", "updatedUser"],
        )
        .await?;
        delete_by_any_field(db, "userPageFilterPreferences", user, &["userId"]).await?;
        pc.purge_access(self).await?;
        purge!(
            self,
            pc,
            content,
            PURGE_FEEDBACK,
            crate::domain::content::service::content_privacy::purge_feedback(
                &pc.db,
                &pc.job.user_id
            )
        );
        purge!(
            self,
            pc,
            content,
            PURGE_REPORTS,
            crate::domain::content::service::content_privacy::purge_reports(
                &pc.db,
                &pc.job.user_id
            )
        );
        pc.delete_session_actions().await?;
        purge!(
            self,
            pc,
            content,
            PURGE_FEED_VIEWS,
            crate::domain::content::service::content_privacy::purge_feed_views(
                &pc.db,
                &pc.job.user_id
            )
        );
        purge!(
            self,
            pc,
            payments,
            PURGE_PAYER_RECORDS,
            crate::domain::payments::service::payment_privacy::purge_payer_records(
                &pc.db,
                &pc.job.user_id
            )
        );
        purge!(
            self,
            pc,
            email,
            PURGE_DELIVERY_DATA,
            crate::domain::email::service::email_privacy::purge_delivery_data(
                &pc.db,
                &pc.job.user_id
            )
        );
        pc.purge_notification_delivery().await?;
        purge!(
            self,
            pc,
            events,
            ANONYMIZE_TICKET_AUDIT,
            crate::domain::events::service::event_privacy::anonymize_ticket_audit(
                &pc.db,
                &pc.job.user_id
            )
        );
        purge!(
            self,
            pc,
            content,
            PURGE_SHARE_TOKENS,
            crate::domain::content::service::content_privacy::purge_share_tokens(
                &pc.db,
                &pc.job.user_id
            )
        );
        purge!(
            self,
            pc,
            events,
            PURGE_FEEDBACK,
            crate::domain::feedback::service::feedback_privacy::purge_feedback(
                &pc.db,
                &pc.job.user_id
            )
        );
        purge!(
            self,
            pc,
            affinity,
            PURGE_TASKS,
            crate::domain::affinity::service::affinity_privacy::purge_tasks(
                &pc.db,
                &pc.job.user_id
            )
        );
        purge!(
            self,
            pc,
            events,
            PURGE_LEADERBOARD,
            crate::domain::events::service::event_privacy::purge_leaderboard(
                &pc.db,
                &pc.job.user_id
            )
        );
        pc.anonymize_help_authors().await?;
        purge!(
            self,
            pc,
            events,
            ANONYMIZE_SCHEDULER_MARKERS,
            crate::domain::events::service::event_privacy::anonymize_scheduler_markers(
                &pc.db,
                &pc.job.user_id
            )
        );
        purge!(
            self,
            pc,
            email,
            ANONYMIZE_AUTHORS,
            crate::domain::email::service::email_privacy::anonymize_authors(
                &pc.db,
                &pc.job.user_id
            )
        );
        pc.anonymize_notification_authors().await?;
        purge!(
            self,
            pc,
            affinity,
            ANONYMIZE_AUTHORS,
            crate::domain::affinity::service::affinity_privacy::anonymize_authors(
                &pc.db,
                &pc.job.user_id
            )
        );

        Ok(())
    }
    async fn unlink(&self, pc: &mut PurgeContext) -> Result<(), Error> {
        purge!(
            self,
            pc,
            operator,
            PREPARE_PURGE_UNLINK,
            crate::domain::operator::service::operator_global_identity::prepare_purge_unlink(
                &pc.db,
                &pc.job.user_id,
                pc.demo
            )
        );
        Ok(())
    }
}
