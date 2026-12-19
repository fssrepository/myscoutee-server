use super::super::dto::rates_dtos::RateMenuItem as Item;
use super::absolute_affinity::{number, text};
use crate::{
    common::util::distance_util::haversine_meters,
    domain::accounts::api::rating_profiles::activity_rate_visible,
};
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
    error::Result,
};
use myscoutee_base::{
    common::{
        distinct_ids, iso, mongo_id,
        util::{first_non_blank, parse_exact_instant},
    },
    domain::accounts::profile_strings,
};
use std::collections::{HashMap, HashSet};
use time::OffsetDateTime;

pub(super) fn rate_id(row: &Document) -> String {
    row.get_object_id("_id")
        .map(|o| o.to_hex())
        .unwrap_or_else(|_| text(row, "_id").into())
}
pub(super) fn optional(s: &str) -> Option<String> {
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_owned())
}
pub(super) fn score(n: f64) -> f64 {
    if n.is_finite() { n.clamp(0., 10.) } else { 0. }
}
pub(super) fn millis(s: &str, fallback: i64, end: bool) -> i64 {
    let date = s.len() == 10;
    let time = if date {
        parse_exact_instant(&format!("{s}T00:00:00Z"))
    } else {
        parse_exact_instant(s)
    };
    time.map_or(fallback, |t| {
        t.unix_timestamp_nanos().div_euclid(1_000_000) as i64
            + if end && date { 86_399_999 } else { 0 }
    })
}
fn direction(given: f64, received: f64, met: bool) -> String {
    match (met, given > 0., received > 0.) {
        (true, _, _) => "met",
        (_, true, true) => "mutual",
        (_, true, _) => "given",
        (_, _, true) => "received",
        _ => "",
    }
    .into()
}
fn snapshot(row: &Document, id: &str) -> Option<Document> {
    let detail = row
        .get_document("ratingSnapshots")
        .ok()?
        .get_document(id)
        .ok()?;
    Some(
        doc! {"version":detail.get("version"),"profileType":detail.get("profileType"),"criteria":detail.get("criteria"),"average":detail.get("average")},
    )
}
fn item(row: &Document, viewer: &Document, now: &str) -> Option<Item> {
    let id = text(viewer, "userId");
    let (owner, first, second) = (
        text(row, "ownerUserId"),
        text(row, "relatedUserId"),
        text(row, "secondaryRelatedUserId"),
    );
    let int = |k: &str| {
        (!matches!(row.get(k), None | Some(Bson::Null))).then(|| number(row, k, 0.) as i32)
    };
    let mut v = Item {
        happened_at: text(row, "createdDate").into(),
        distance_meters_exact: int("distanceMetersExact").map(|d| d.max(0)),
        ..Default::default()
    };
    if row.get_bool("aggregated") == Ok(true) {
        let other = if id == first {
            second
        } else if id == second {
            first
        } else {
            return None;
        };
        if other.is_empty() || profile_strings(row, "ratedUserIds").iter().any(|u| u == id) {
            return None;
        }
        v.user_id = other.into();
        v.id = format!("pair-received:{id}:{other}");
        v.mode = "pair".into();
        v.direction = "received".into();
        v.event_name = "Pair rate".into();
        v.social_context = optional(text(row, "socialContext"));
        v.bridge_user_id = optional(text(row, "bridgeUserId"));
        v.bridge_count = int("bridgeCount");
        v.score_received = number(row, "scoreReceived", 0.);
        v.rating_snapshot = snapshot(row, "aggregate");
        v.rating_domain = Some("dating-pair".into());
        return Some(v);
    }
    if owner.is_empty() || id != owner && id != first && id != second {
        return None;
    }
    v.id = optional(text(row, "syncKey")).unwrap_or_else(|| rate_id(row));
    v.happened_at = first_non_blank([&*v.happened_at, text(row, "updatedDate"), now])
        .unwrap_or_default()
        .into();
    v.met = row.get_bool("met") == Ok(true);
    let (mut given, mut received) = (
        score(number(row, "scoreGiven", 0.)),
        score(number(row, "scoreReceived", 0.)),
    );
    if id != owner {
        std::mem::swap(&mut given, &mut received)
    }
    v.score_given = given;
    v.score_received = received;
    v.direction = direction(given, received, v.met && ((given > 0.) == (received > 0.)));
    if v.direction.is_empty()
        || v.direction == "met" && millis(&v.happened_at, 0, false) > millis(now, 0, false)
    {
        return None;
    }
    let social = text(row, "socialContext");
    if text(row, "mode").eq_ignore_ascii_case("pair") {
        if id != owner || first.is_empty() || second.is_empty() || first == second {
            return None;
        }
        if v.direction != "met" {
            if (id == first || id == second) && given <= 0. && received > 0. {
                return None;
            }
            v.direction = "given".into()
        }
        v.mode = "pair".into();
        v.user_id = first.into();
        v.secondary_user_id = Some(second.into());
        if social == "separated-friends" {
            v.social_context = Some(social.into());
            v.bridge_count = Some(2)
        }
    } else {
        v.mode = "individual".into();
        v.user_id = if id == owner { first } else { owner }.into();
        if v.user_id.is_empty() || v.user_id == id {
            return None;
        }
        if social == "friends-in-common" {
            v.social_context = Some(social.into());
            v.bridge_user_id =
                optional(text(row, "bridgeUserId")).filter(|b| b != id && b != &v.user_id);
            v.bridge_count = int("bridgeCount").map(|n| n.max(1));
        }
    }
    v.event_name = optional(text(row, "eventName"))
        .unwrap_or_else(|| if v.direction == "met" { "Met" } else { "Rate" }.into());
    v.distance_meters_exact.get_or_insert_with(|| {
        haversine_meters(
            viewer,
            &doc! {"locationCoordinates":row.get("ownerLocation")},
        )
        .unwrap_or_default()
        .round() as i32
    });
    v.rating_snapshot = snapshot(row, id);
    v.campaign_id = optional(text(row, "campaignId"));
    if v.campaign_id.is_some() {
        v.rating_domain = Some("campaign".into())
    }
    Some(v)
}

fn campaign_items(items: Vec<Item>, viewer: &str, campaign: &str) -> Vec<Item> {
    let mut groups = HashMap::<String, Vec<Item>>::new();
    let mut result = Vec::new();
    for v in items {
        if v.mode == "individual" {
            groups.entry(v.user_id.clone()).or_default().push(v)
        } else {
            result.push(v)
        }
    }
    for (id, mut rows) in groups {
        rows.sort_by(|a, b| b.happened_at.cmp(&a.happened_at));
        let mut v = rows[0].clone();
        v.id = format!("game-card:{viewer}:{id}:campaign:{campaign}");
        // Within a single campaign only the latest positive value counts in each direction.
        for row in rows {
            if v.score_given <= 0. {
                v.score_given = row.score_given
            }
            if v.score_received <= 0. {
                v.score_received = row.score_received
            }
            if v.rating_snapshot.is_none() {
                v.rating_snapshot = row.rating_snapshot
            }
            v.met |= row.met;
        }
        v.score_given = (v.score_given * 100.).round() / 100.;
        v.score_received = (v.score_received * 100.).round() / 100.;
        v.direction = direction(v.score_given, v.score_received, v.met);
        result.push(v)
    }
    result
}

fn query(id: &str, campaign: &str) -> Document {
    if !campaign.is_empty() {
        return doc! {"campaignId":campaign,"$or":[{"ownerUserId":id},{"relatedUserId":id},{"secondaryRelatedUserId":id}]};
    }
    doc! {"campaignId":null,"$or":[
    {"mode":"single","$or":[{"ownerUserId":id},{"relatedUserId":id}]},
    {"mode":"pair","aggregated":{"$ne":true},"ownerUserId":id,"scoreGiven":{"$gt":0}},
    {"mode":"pair","aggregated":true,"ratedUserIds":{"$ne":id},"$or":[{"relatedUserId":id},{"secondaryRelatedUserId":id}]}
    ]}
}

async fn domain(db: &Database, workspace: &str) -> Result<&'static str> {
    if !workspace.is_empty()
        && let Some(group) = db
            .collection::<Document>("communityGroups")
            .find_one(doc! {"_id":mongo_id::value(workspace)})
            .projection(doc! {"groupType":1})
            .await?
    {
        return Ok(match text(&group, "groupType") {
            "work" => "work",
            "community" => "service-interest",
            _ => "dating",
        });
    }
    Ok("dating")
}

fn ids(v: &Item) -> impl Iterator<Item = &str> {
    [
        Some(v.user_id.as_str()),
        v.secondary_user_id.as_deref(),
        v.bridge_user_id.as_deref(),
    ]
    .into_iter()
    .flatten()
    .filter(|s| !s.is_empty())
}
pub(super) fn display_ids(items: &[Item]) -> Vec<String> {
    distinct_ids(items.iter().flat_map(ids))
}

pub(super) async fn rate_items(
    db: &Database,
    viewer: &Document,
    campaign: &str,
) -> Result<Vec<Item>> {
    let id = text(viewer, "userId");
    let mut items = Vec::new();
    if id.is_empty() {
        return Ok(items);
    }
    let mut rows = db
        .collection::<Document>("userRates")
        .find(query(id, campaign))
        .await?;
    let now = iso(OffsetDateTime::now_utc());
    while let Some(row) = rows.try_next().await? {
        if let Some(v) = item(&row, viewer, &now) {
            items.push(v)
        }
    }
    if !campaign.is_empty() {
        items = campaign_items(items, id, campaign)
    } else {
        let default_domain = domain(db, text(viewer, "workspaceGroupId")).await?;
        let mut summaries = db
            .collection::<Document>("campaignRatingSummaries")
            .find(doc! {"$or":[{"leftUserId":id},{"rightUserId":id}]})
            .await?;
        let mut people = HashSet::new();
        let mut combined = Vec::new();
        while let Some(row) = summaries.try_next().await? {
            let left = text(&row, "leftUserId");
            let other = if left == id {
                text(&row, "rightUserId")
            } else {
                left
            };
            people.insert(other.to_owned());
            if let Ok(rate) = row.get_document("rate")
                && let Some(mut v) = item(rate, viewer, &now)
            {
                v.id = format!("game-card:{id}:{}", v.user_id);
                v.campaign_id = None;
                combined.push(v)
            }
        }
        items.retain(|v| v.mode != "individual" || !people.contains(&v.user_id));
        items.append(&mut combined);
        for v in &mut items {
            let pair = v.mode == "pair"
                || v.rating_snapshot
                    .as_ref()
                    .is_some_and(|s| text(s, "profileType") == "dating-pair");
            v.rating_domain = Some(
                if v.mode == "individual" && people.contains(&v.user_id) {
                    "campaign"
                } else if pair {
                    "dating-pair"
                } else {
                    default_domain
                }
                .into(),
            );
        }
    }
    let users = load_users(db, &display_ids(&items), true).await?;
    let mut map = HashMap::<String, Item>::new();
    for v in items {
        if !v.id.is_empty()
            && map.get(&v.id).is_none_or(|old| {
                millis(&v.happened_at, 0, false) >= millis(&old.happened_at, 0, false)
            })
        {
            map.insert(v.id.clone(), v);
        }
    }
    Ok(map
        .into_values()
        .filter(|v| {
            ids(v).all(|uid| uid == id || users.get(uid).is_some_and(activity_rate_visible))
        })
        .collect())
}

pub(super) async fn load_users(
    db: &Database,
    ids: &[String],
    brief: bool,
) -> Result<HashMap<String, Document>> {
    let mut result = HashMap::new();
    if ids.is_empty() {
        return Ok(result);
    }
    let users = db.collection::<Document>("users");
    let mut q = users.find(doc! {"userId":{"$in":ids}});
    if brief {
        q=q.projection(doc!{"userId":1,"workspaceGroupId":1,"operator":1,"profileStatus":1,"status":1,"name":1,"age":1,"images":1,"locationCoordinates":1})
    }
    let mut users = q.await?;
    while let Some(user) = users.try_next().await? {
        result.insert(text(&user, "userId").to_owned(), user);
    }
    Ok(result)
}
pub async fn query_rates(db: &Database, viewer: &Document, campaign: &str) -> Result<Vec<Item>> {
    let mut items = rate_items(db, viewer, campaign.trim()).await?;
    items.sort_by_cached_key(|v| {
        (
            std::cmp::Reverse(millis(&v.happened_at, 0, false)),
            v.id.clone(),
        )
    });
    Ok(items)
}
