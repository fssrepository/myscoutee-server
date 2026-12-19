use crate::common::measurement::mongo_evidence::Source;
use mongodb::bson::{Document, doc};

pub fn messages(window: &Document) -> Source {
    Source {
        collection: "chatMessages",
        filter: doc! {"sentAtIso":window,"senderAvatar.id":{"$exists":true,"$ne":""},"deletedAtIso":{"$in":[null,""]}},
        user: "$senderAvatar.id",
        action: "message",
        timestamp: "$sentAtIso".into(),
        id: doc! {"$concat":["chat:","$chatId",":","$id"]},
    }
}
