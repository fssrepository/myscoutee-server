use super::super::dto::auth_dtos::UserGameFilterPreferences;
use mongodb::{
    Database,
    bson::{self, doc},
};
use myscoutee_base::common::iso;
use time::OffsetDateTime;
use uuid::Uuid;

pub async fn preferences(
    db: &Database,
    id: &str,
) -> mongodb::error::Result<Option<UserGameFilterPreferences>> {
    let mut value = db
        .collection::<UserGameFilterPreferences>("userFilterPreferences")
        .find_one(doc! {"userId":id})
        .await?;
    if let Some(v) = &mut value {
        v.normalize()
    }
    Ok(value)
}
pub async fn save(
    db: &Database,
    id: &str,
    mut prefs: UserGameFilterPreferences,
) -> mongodb::error::Result<()> {
    prefs.normalize();
    let mut fields = bson::to_document(&prefs)?;
    let now = iso(OffsetDateTime::now_utc());
    fields.insert("updatedDate", &now);
    fields.insert("updatedUser", id);
    db.collection::<UserGameFilterPreferences>("userFilterPreferences").update_one(doc!{"userId":id},doc!{"$set":fields,"$setOnInsert":{"createdDate":now,"createdUser":id,"syncKey":Uuid::new_v4().to_string()}}).upsert(true).await?;
    Ok(())
}
