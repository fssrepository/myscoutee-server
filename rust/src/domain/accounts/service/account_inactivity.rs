use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
    error::Result,
    options::ReturnDocument,
};
use myscoutee_base::{
    common::parse_instant,
    domain::accounts::service::profile_status_work::{StatusObserver, deliver_status},
};
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

pub struct Outcome {
    pub status: &'static str,
    pub detail_key: &'static str,
    pub profile: Option<Document>,
    pub next_due: Option<OffsetDateTime>,
}

pub async fn inactivate(
    db: &Database,
    demo: bool,
    uid: &str,
    days: i32,
    now: OffsetDateTime,
    observer: &StatusObserver,
) -> Result<Outcome> {
    let missing = Outcome {
        status: "skipped",
        detail_key: "missing",
        profile: None,
        next_due: None,
    };
    if uid.is_empty() {
        return Ok(missing);
    }
    let users = db.collection::<Document>("users");
    let Some(user) = users
        .find_one(doc! {"userId":uid})
        .projection(doc! {"userId":1,"email":1,"status":1,"profileStatus":1,"devices":1})
        .await?
    else {
        return Ok(missing);
    };
    if user.get_str("status") == Ok("D") || user.get_str("profileStatus") == Ok("deleted") {
        return Ok(missing);
    }
    let mut latest = user
        .get_array("devices")
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_document())
        .flat_map(|device| {
            ["lastSeenAtIso", "lastRegisteredAtIso"]
                .into_iter()
                .filter_map(move |key| device.get_str(key).ok().and_then(parse_instant))
        })
        .max();
    let duration = Duration::days(i64::from(days));
    let threshold = now.saturating_sub(duration);
    // An older session cannot extend this deadline. Include the boundary day for time zones.
    let cutoff = latest
        .unwrap_or(threshold)
        .max(threshold)
        .saturating_sub(Duration::DAY);
    let mut actions = db
        .collection::<Document>("userSessionActions")
        .find(doc! {"userId":uid,"createdDate":{"$gte":cutoff.date().to_string()}})
        .projection(doc! {"_id":0,"createdDate":1})
        .await?;
    while let Some(action) = actions.try_next().await? {
        latest = latest.max(action.get_str("createdDate").ok().and_then(parse_instant));
    }
    if let Some(at) = latest.filter(|at| *at > threshold) {
        return Ok(Outcome {
            status: "scheduled",
            detail_key: "active",
            profile: Some(user),
            next_due: Some(at.saturating_add(duration)),
        });
    }
    if user.get_str("profileStatus") == Ok("inactive") || user.get_str("status") == Ok("I") {
        return Ok(Outcome {
            detail_key: "inactive",
            profile: Some(user),
            ..missing
        });
    }
    let filter = doc! {"_id":user.get("_id"),"profileStatus":user.get("profileStatus"),"status":user.get("status")};
    let update = doc! {"$set":{"profileStatus":"inactive","status":"I","profileStatusWork":Uuid::new_v4().to_string()}};
    let saved = users
        .find_one_and_update(filter, update)
        .return_document(ReturnDocument::After)
        .await?
        .ok_or_else(|| mongodb::error::Error::custom("profile status changed"))?;
    deliver_status(db, demo, &saved, Some(observer)).await;
    Ok(Outcome {
        status: "completed",
        detail_key: "deactivated",
        profile: Some(user),
        next_due: None,
    })
}
