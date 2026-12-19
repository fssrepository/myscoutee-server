use crate::common::measurement::mongo_evidence::Source;
use mongodb::bson::{Document, doc};

pub fn attendance(window: &Document) -> Source {
    Source {
        collection: "feedbackStates",
        filter: doc! {"removed":{"$ne":true},"submittedAtIso":window},
        user: "$viewerUserId",
        action: "verified-attendance",
        timestamp: "$submittedAtIso".into(),
        id: doc! {"$concat":["attendance:","$eventId"]},
    }
}

use crate::common::measurement::mongo_evidence::Evidence;
use futures_util::TryStreamExt;
use mongodb::Database;
use std::collections::HashMap;

pub async fn verified<'a>(
    db: &Database,
    batch: &'a [Evidence],
) -> mongodb::error::Result<HashMap<&'a str, HashMap<&'a str, bool>>> {
    let mut pairs = HashMap::new();
    let mut events = vec![];
    let mut users = vec![];
    for row in batch {
        if let (Some(event), Some(user)) = (row.event_id.as_deref(), row.user_id.as_deref()) {
            pairs
                .entry(event)
                .or_insert_with(HashMap::new)
                .insert(user, false);
            events.push(event);
            users.push(user);
        }
    }
    if !events.is_empty() {
        let mut members=db.collection::<Document>("activityMembers").find(doc!{"ownerType":"event","ownerId":{"$in":events},"userId":{"$in":users},"status":"accepted"}).projection(doc!{"_id":0,"ownerId":1,"userId":1}).await?;
        while let Some(member) = members.try_next().await? {
            if let (Ok(event), Ok(user)) = (member.get_str("ownerId"), member.get_str("userId")) {
                if let Some(accepted) = pairs.get_mut(event).and_then(|users| users.get_mut(user)) {
                    *accepted = true;
                }
            }
        }
    }
    Ok(pairs)
}
