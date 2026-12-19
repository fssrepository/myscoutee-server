pub async fn purge_payer_records(db: &mongodb::Database, user: &str) -> mongodb::error::Result<()> {
    myscoutee_base::common::delete_by_any_field(db, "payments", user, &["userId"]).await
}
