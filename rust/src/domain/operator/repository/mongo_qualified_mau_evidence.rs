use crate::{
    common::measurement::mongo_evidence::{BATCH_SIZE, Evidence},
    domain::{
        accounts::service::measurement_eligibility::eligible,
        affinity::service::rating_measurement::rates,
        assets::service::asset_measurement::bookings,
        chat::service::chat_measurement::messages,
        events::service::event_measurement::{hosts, joins},
        feedback::service::feedback_measurement::{attendance, verified},
    },
};
use futures_util::TryStreamExt;
use mongodb::{Database, bson::doc};
use myscoutee_base::common::bootstrap::Error;

// Merge by the same four sort keys as MongoDB. Source order breaks ties.
pub async fn read(
    db: &Database,
    start: &str,
    end: &str,
    mut consume: impl FnMut(&Evidence) -> Result<(), Error>,
) -> Result<(), Error> {
    let window = doc! {"$gte":start,"$lt":end};
    let mut streams = Vec::with_capacity(6);
    for source in [
        rates(&window),
        joins(&window),
        messages(&window),
        hosts(&window),
        bookings(&window),
        attendance(&window),
    ] {
        let mut cursor = source.open(db).await?;
        let head = cursor.try_next().await?;
        streams.push((head, cursor));
    }
    let mut batch = Vec::with_capacity(BATCH_SIZE);
    loop {
        let next = streams
            .iter()
            .enumerate()
            .filter_map(|(i, (head, _))| Some((head.as_ref()?, i)))
            .min()
            .map(|(_, i)| i);
        if let Some(i) = next {
            let (head, cursor) = &mut streams[i];
            batch.push(head.take().unwrap());
            *head = cursor.try_next().await?;
            if batch.len() < BATCH_SIZE {
                continue;
            }
        }
        if !batch.is_empty() {
            let allowed = eligible(db, &batch).await?;
            let attendance = verified(db, &batch).await?;
            for row in &batch {
                let Some(user) = row
                    .user_id
                    .as_deref()
                    .filter(|user| allowed.contains(*user))
                else {
                    continue;
                };
                if row.action_type == "verified-attendance"
                    && attendance
                        .get(row.event_id.as_deref().unwrap_or(""))
                        .and_then(|users| users.get(user))
                        != Some(&true)
                {
                    continue;
                }
                consume(row)?;
            }
            batch.clear();
        }
        if next.is_none() {
            return Ok(());
        }
    }
}
