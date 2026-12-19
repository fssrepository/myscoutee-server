use super::{
    absolute_affinity::{number, text},
    affinity_calculation::participants,
    affinity_recompute_task::user_changed,
    home_game_rating_projection::refresh_home_ratings,
    pair_rating_projection::rating_pair,
    user_rates::{millis, rate_id, score},
};
use crate::domain::accounts::{
    api::friendship_projections::{Meeting, project_meetings},
    service::organizer_following::refresh_for_viewers,
};
use mongodb::{Database, bson::Document};
use myscoutee_base::{
    common::{bootstrap::Error, distinct_ids, first_non_blank},
    domain::notifications::{NotificationDelivery, NotificationIntent, Outbox},
};
use std::collections::{BTreeMap, HashMap};
use time::OffsetDateTime;
pub(super) async fn project_mutual_meetings(
    db: &Database,
    rates: &[Document],
) -> Result<(), Error> {
    let mut pairs = HashMap::new();
    for r in rates {
        if text(r, "mode") != "single"
            || r.get_bool("met") != Ok(true)
            || number(r, "scoreGiven", 0.) <= 0.
            || number(r, "scoreReceived", 0.) <= 0.
        {
            continue;
        }
        if let Some(pair) = rating_pair(r) {
            pairs.insert(pair, r);
        }
    }
    if pairs.is_empty() {
        return Ok(());
    }
    let viewers = distinct_ids(pairs.keys().flat_map(|(a, b)| [a.as_str(), b.as_str()]));
    let now = (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64;
    let meetings = pairs.iter().map(|((left, right), r)| Meeting {
        left,
        right,
        event_id: text(r, "metEventId"),
        event_name: text(r, "eventName"),
        projected_at_ms: millis(
            first_non_blank([text(r, "updatedDate"), text(r, "createdDate")]).unwrap_or_default(),
            now,
            false,
        ),
    });
    project_meetings(db, meetings).await?;
    refresh_for_viewers(db, &viewers)
        .await
        .map_err(|e| format!("refresh followed events: {e}"))?;
    Ok(())
}
async fn notify_rating(outbox: &Outbox<'_>, r: &Document, previous: f64) -> Result<(), Error> {
    let given = score(number(r, "scoreGiven", 0.));
    if given <= 0. || given == previous {
        return Ok(());
    }
    let owner = text(r, "ownerUserId");
    let ids = distinct_ids(
        [text(r, "relatedUserId"), text(r, "secondaryRelatedUserId")]
            .into_iter()
            .filter(|id| *id != owner),
    );
    if ids.is_empty() {
        return Ok(());
    }
    let id = rate_id(r);
    let mut link = "/game?ratings=1".to_owned();
    let mut payload = BTreeMap::from([
        ("rateId".into(), id.clone()),
        ("mode".into(), text(r, "mode").to_owned()),
        ("senderUserId".into(), owner.to_owned()),
    ]);
    let campaign = text(r, "campaignId");
    if !campaign.is_empty() {
        use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
        const FORM: &AsciiSet = &NON_ALPHANUMERIC
            .remove(b'-')
            .remove(b'.')
            .remove(b'_')
            .remove(b'*');
        link.push_str("&campaignId=");
        link.push_str(
            &utf8_percent_encode(campaign, FORM)
                .to_string()
                .replace("%20", "+"),
        );
        payload.insert("campaignId".into(), campaign.to_owned());
    }
    const ICON: &str = "/assets/logo/heart.webp";
    outbox
        .enqueue(&NotificationIntent {
            r#type: "user-rated".into(),
            entity_type: "user-rate".into(),
            entity_id: id.clone(),
            recipient_scope: "rated-users".into(),
            recipient_user_ids: ids,
            title: "New rating".into(),
            body: "You received a new rating.".into(),
            click_url: link,
            icon_url: ICON.into(),
            badge_url: ICON.into(),
            tag: format!("user-rated-{id}"),
            payload,
            created_user: owner.into(),
        })
        .await?;
    Ok(())
}
pub(super) async fn finish_ratings(
    outbox: &Outbox<'_>,
    rows: &[Document],
    previous: &[f64],
    users: &HashMap<String, Document>,
    owners: &[String],
) -> Result<(), Error> {
    let db = outbox.db;
    for id in participants(rows) {
        if let Some(u) = users.get(&id) {
            user_changed(db, u).await?;
        }
    }
    project_mutual_meetings(db, rows).await?;
    for (r, prior) in rows.iter().zip(previous) {
        notify_rating(outbox, r, *prior).await?;
    }
    refresh_home_ratings(db, owners, Some(rows)).await?;
    Ok(())
}
