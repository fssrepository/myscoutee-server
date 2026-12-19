use crate::domain::accounts::service::deleted_account_purge::AccountPurge;
use mongodb::{
    Database,
    bson::{Document, doc},
    error::Result,
};
use myscoutee_base::{
    common::delete_by_any_field,
    domain::integrations::service::participant_privacy::ParticipantRecords,
};

impl ParticipantRecords for AccountPurge {
    async fn remove_participant_invites(&self, db: &Database, user: &str) -> Result<()> {
        delete_by_any_field(
            db,
            "integrationParticipantInvites",
            user,
            &["ownerUserId", "claimedUserId"],
        )
        .await
    }
    async fn remove_external_ids(&self, db: &Database, user: &str) -> Result<()> {
        delete_by_any_field(db, "integrationExternalIds", user, &["ownerUserId"]).await?;
        db.collection::<Document>("integrationExternalIds")
            .delete_many(doc! {"resourceType":"participant","internalId":user})
            .await?;
        Ok(())
    }
}
