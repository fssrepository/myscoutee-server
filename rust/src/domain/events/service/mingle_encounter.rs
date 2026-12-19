use super::{
    activities_members::text, activities_mingle::SESSIONS, event_job_queries::event_owned,
    event_ownership::chat_navigation_events, event_ticket::ticket_admin,
};
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
    error::Result,
};
use std::collections::HashMap;

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MinglePublication {
    #[serde(rename = "_id")]
    id: Bson,
    pub event_id: String,
    pub revision: i32,
    #[serde(skip)]
    pub owner: Option<String>,
}

fn unpublished() -> Document {
    doc! {"status":"COMPLETED","encountersPublished":false}
}

pub(crate) async fn has_pending_publication(db: &Database) -> Result<bool> {
    Ok(db
        .collection::<Document>(SESSIONS)
        .find_one(unpublished())
        .projection(doc! {"_id":1})
        .await?
        .is_some())
}

pub(crate) async fn pending_publication(
    db: &Database,
    group: Option<&str>,
) -> Result<Vec<MinglePublication>> {
    let mut pipeline = vec![
        doc! {"$match":unpublished()},
        doc! {"$sort":{"updatedAtIso":1}},
    ];
    pipeline.extend(event_owned(db, group, "eventId").await?);
    pipeline.extend([
        doc! {"$limit":20},
        doc! {"$project":{"eventId":1,"revision":1}},
    ]);
    db.collection::<Document>(SESSIONS)
        .aggregate(pipeline)
        .with_type::<MinglePublication>()
        .await?
        .try_collect()
        .await
}

pub(crate) async fn publication_owners(
    db: &Database,
    sessions: &mut [MinglePublication],
) -> Result<()> {
    let ids: Vec<_> = sessions.iter().map(|s| s.event_id.clone()).collect();
    let rows = chat_navigation_events(db, &ids).await?;
    let mut owners = HashMap::new();
    for r in &rows {
        let owner = text(r, "ownerUserId");
        if ticket_admin(r, owner) {
            owners.entry(text(r, "sourceId")).or_insert(owner);
        }
    }
    for s in sessions {
        s.owner = owners.get(s.event_id.as_str()).map(|id| (*id).to_owned())
    }
    Ok(())
}

impl MinglePublication {
    pub async fn acknowledge(&self, db: &Database) -> Result<()> {
        let mut filter = unpublished();
        filter.insert("_id", &self.id);
        filter.insert("revision", self.revision);
        db.collection::<Document>(SESSIONS)
            .update_one(
                filter,
                doc! {"$set":{"encountersPublished":true},"$inc":{"documentVersion":1_i64}},
            )
            .await?;
        Ok(())
    }
}
