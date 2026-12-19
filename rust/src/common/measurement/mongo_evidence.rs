use mongodb::{
    Cursor, Database,
    bson::{Bson, Document, doc},
};
use serde::Deserialize;

pub const BATCH_SIZE: usize = 1000;

#[derive(Debug, Deserialize, Eq, PartialEq, Ord, PartialOrd)]
#[serde(rename_all = "camelCase")]
pub struct Evidence {
    pub user_id: Option<String>,
    pub occurred_at: Option<String>,
    pub action_type: String,
    pub source_id: Option<String>,
    pub event_id: Option<String>,
}

pub struct Source {
    pub collection: &'static str,
    pub filter: Document,
    pub user: &'static str,
    pub action: &'static str,
    pub timestamp: Bson,
    pub id: Document,
}

impl Source {
    pub async fn open(self, db: &Database) -> mongodb::error::Result<Cursor<Evidence>> {
        let mut fields = doc! {"_id":0,"userId":self.user,"actionType":self.action,"occurredAt":self.timestamp,"sourceId":self.id};
        if self.action == "verified-attendance" {
            fields.insert("eventId", 1);
        }
        Ok(db
            .collection::<Document>(self.collection)
            .aggregate([
                doc! {"$match":self.filter},
                doc! {"$project":fields},
                doc! {"$sort":{"userId":1,"occurredAt":1,"actionType":1,"sourceId":1}},
            ])
            .allow_disk_use(true)
            .batch_size(BATCH_SIZE as u32)
            .await?
            .with_type())
    }
}
