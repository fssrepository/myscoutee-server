use crate::common::measurement::mongo_evidence::Source;
use mongodb::bson::{Document, doc};

pub fn rates(window: &Document) -> Source {
    Source {
        collection: "userRates",
        filter: doc! {"scoreGiven":{"$gt":0},"$or":[{"updatedDate":window},{"updatedDate":{"$in":[null,""]},"createdDate":window}]},
        user: "$ownerUserId",
        action: "rate",
        timestamp:
            doc! {"$cond":[{"$in":["$updatedDate",[null,""]]},"$createdDate","$updatedDate"]}.into(),
        id: doc! {"$toString":"$_id"},
    }
}
