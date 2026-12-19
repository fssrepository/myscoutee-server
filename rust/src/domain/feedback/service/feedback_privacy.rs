pub async fn purge_feedback(db: &mongodb::Database, user: &str) -> mongodb::error::Result<()> {
    myscoutee_base::common::delete_by_any_field(
        db,
        "feedbackAnswers",
        user,
        &["viewerUserId", "targetUserId", "createdUser", "updatedUser"],
    )
    .await?;
    myscoutee_base::common::delete_by_any_field(
        db,
        "feedbackStates",
        user,
        &["viewerUserId", "createdUser", "updatedUser"],
    )
    .await
}
