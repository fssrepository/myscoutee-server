use crate::common::measurement::mongo_evidence::Source;
use mongodb::bson::{Document, doc};

pub fn bookings(window: &Document) -> Source {
    Source {
        collection: "assetRequests",
        filter: doc! {"status":"accepted","booking":{"$ne":null},"userId":{"$exists":true,"$ne":""},"requestedAtIso":window},
        user: "$userId",
        action: "book",
        timestamp: "$requestedAtIso".into(),
        id: doc! {"$concat":["booking:",{"$toString":"$_id"}]},
    }
}
