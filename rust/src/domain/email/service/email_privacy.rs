use mongodb::{Database, error::Result};
use myscoutee_base::common::{anonymize, delete_by_any_field};
pub async fn purge_delivery_data(db: &Database, user: &str) -> Result<()> {
    delete_by_any_field(
        db,
        "scheduledMessageTasks",
        user,
        &["userId", "createdUser", "updatedUser"],
    )
    .await?;
    delete_by_any_field(
        db,
        "scheduledMessageDeliveries",
        user,
        &["userId", "createdUser"],
    )
    .await?;
    delete_by_any_field(
        db,
        "scheduledMessageRuns",
        user,
        &["createdUser", "updatedUser"],
    )
    .await?;
    delete_by_any_field(
        db,
        "emailOutbox",
        user,
        &["userId", "createdUser", "updatedUser"],
    )
    .await
}
pub async fn anonymize_authors(db: &Database, user: &str) -> Result<()> {
    for name in ["emailTemplates", "emailCampaignRules"] {
        anonymize(db, name, user, &["createdUser", "updatedUser"]).await?
    }
    Ok(())
}
