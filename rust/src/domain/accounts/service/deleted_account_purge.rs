use crate::domain::{
    affinity::service::affinity_privacy::purge_ratings, assets::service::asset_privacy as assets,
    content::service::content_privacy as content, email::service::email_privacy as email,
    events::service::event_privacy as events,
    operator::service::operator_global_identity::prepare_purge_unlink,
    platform::service::job_group_scope::workspace_base_ids,
};
use mongodb::Database;
use myscoutee_base::{
    common::{anonymize, bootstrap::Error, delete_by_any_field},
    domain::accounts::service::{
        deleted_account_purge::{ProductPurge, PurgeContext, PurgeScope},
        home_user_profile::count,
    },
};

pub struct AccountPurge;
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
        events::purge_owned_events(pc).await?;
        pc.mark("owned-assets").await?;
        let ids = assets::purge_owned_media(pc).await?;
        events::purge_memberships(&pc.db, "asset", &pc.job.owned_asset_ids).await?;
        assets::delete_owned_records(&pc.db, &pc.job.user_id, ids).await?;
        pc.mark("memberships").await?;
        events::purge_member(&pc.db, &pc.job.user_id).await?;
        pc.mark("asset-requests").await?;
        assets::purge_requests(&pc.db, &pc.job.user_id).await?;
        pc.mark("activity-resources").await?;
        events::purge_activity_resources(pc).await?;
        pc.mark("idea-posts").await?;
        content::purge_idea_posts(pc).await
    }
    async fn references(&self, pc: &mut PurgeContext) -> Result<(), Error> {
        let db = &pc.db;
        let user = &pc.job.user_id;
        delete_by_any_field(db, "contactAccessOperations", user, &["actor", "target"]).await?;
        purge_ratings(db, user).await?;
        for name in ["userAffinityEdges", "userFriendships"] {
            delete_by_any_field(db, name, user, &["leftUserId", "rightUserId"]).await?;
        }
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
        delete_by_any_field(
            db,
            "userFeedback",
            user,
            &["userId", "createdUser", "updatedUser"],
        )
        .await?;
        delete_by_any_field(
            db,
            "userReports",
            user,
            &["userId", "targetUserId", "createdUser", "updatedUser"],
        )
        .await?;
        pc.delete_session_actions().await?;
        delete_by_any_field(db, "photoFeedViews", user, &["userId"]).await?;
        delete_by_any_field(db, "payments", user, &["userId"]).await?;
        email::purge_delivery_data(db, user).await?;
        pc.purge_notification_delivery().await?;
        anonymize(
            db,
            "eventTicketAudit",
            user,
            &["holderUserId", "actorUserId", "originalUsedByUserId"],
        )
        .await?;
        delete_by_any_field(db, "shareTokens", user, &["ownerUserId"]).await?;
        delete_by_any_field(
            db,
            "feedbackAnswers",
            user,
            &["viewerUserId", "targetUserId", "createdUser", "updatedUser"],
        )
        .await?;
        delete_by_any_field(
            db,
            "feedbackStates",
            user,
            &["viewerUserId", "createdUser", "updatedUser"],
        )
        .await?;
        delete_by_any_field(
            db,
            "affinityRecomputeTasks",
            user,
            &["targetId", "createdUser", "updatedUser"],
        )
        .await?;
        delete_by_any_field(
            db,
            "affinityRecomputeTasks",
            &format!("USER:{user}"),
            &["targetId"],
        )
        .await?;
        delete_by_any_field(
            db,
            "eventLeaderboardEntries",
            user,
            &[
                "memberId",
                "homeMemberId",
                "awayMemberId",
                "createdUser",
                "updatedUser",
            ],
        )
        .await?;
        pc.anonymize_help_authors().await?;
        anonymize(db, "schedulerPlanMarkers", user, &["updatedUser"]).await?;
        email::anonymize_authors(db, user).await?;
        pc.anonymize_notification_authors().await?;
        anonymize(db, "affinityConfigs", user, &["changedUser"]).await?;
        Ok(())
    }
    async fn unlink(&self, pc: &mut PurgeContext) -> Result<(), Error> {
        prepare_purge_unlink(&pc.db, &pc.job.user_id, pc.demo).await
    }
}
