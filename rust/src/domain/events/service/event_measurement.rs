use crate::common::measurement::mongo_evidence::Source;
use mongodb::bson::{Document, doc};

pub fn joins(window: &Document) -> Source {
    Source {
        collection: "activityMembers",
        filter: doc! {"ownerType":"event","status":"accepted","actionAtIso":window},
        user: "$userId",
        action: "join",
        timestamp: "$actionAtIso".into(),
        id: doc! {"$concat":["event:","$ownerId",":",{"$toString":"$_id"}]},
    }
}
pub fn hosts(window: &Document) -> Source {
    Source {
        collection: "events",
        filter: doc! {"status":"A","generated":{"$ne":true},"creatorUserId":{"$exists":true,"$ne":""},"createdDate":window},
        user: "$creatorUserId",
        action: "host",
        timestamp: "$createdDate".into(),
        id: doc! {"$concat":["event:",{"$ifNull":["$sourceId",{"$toString":"$_id"}]}]},
    }
}
