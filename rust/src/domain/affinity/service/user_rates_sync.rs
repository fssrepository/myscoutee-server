use super::super::dto::rates_dtos::{
    UserRateRecord as Input, UserRatesSyncRequest, UserRatesSyncResponse,
};
use super::{
    absolute_affinity::{number, text},
    pair_rating_projection::{persist, valid_snapshot},
    rating_updates::finish_ratings,
    user_rates::{load_users, rate_id, score},
};
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc, oid::ObjectId},
};
use myscoutee_base::{
    common::{bootstrap::Error, distinct_ids, first_non_blank, iso, mongo_id},
    domain::notifications::Outbox,
};
use std::collections::HashMap;
use time::OffsetDateTime;
use tokio::sync::Mutex;

fn s(v: &Option<String>) -> &str {
    v.as_deref().unwrap_or_default().trim()
}
#[derive(PartialEq, Eq, Hash)]
struct Key {
    owner: String,
    mode: String,
    first: String,
    second: String,
    campaign: String,
}
impl Key {
    fn stored(row: &Document) -> Self {
        Self {
            owner: text(row, "ownerUserId").into(),
            mode: text(row, "mode").into(),
            first: text(row, "relatedUserId").into(),
            second: text(row, "secondaryRelatedUserId").into(),
            campaign: text(row, "campaignId").into(),
        }
    }
    fn input(q: &Input) -> Option<Self> {
        let (a, b) = (s(&q.from_user_id), s(&q.to_user_id));
        let mode = s(&q.mode).to_lowercase();
        let mut owner = s(&q.owner_user_id);
        if a.is_empty() || b.is_empty() || a == b {
            return None;
        }
        let (first, second) = match mode.as_str() {
            "single" => {
                if owner.is_empty() {
                    owner = a
                }
                (
                    if owner == a {
                        b
                    } else if owner == b {
                        a
                    } else {
                        return None;
                    },
                    "",
                )
            }
            "pair" if !owner.is_empty() => (a, b),
            _ => return None,
        };
        Some(Self {
            owner: owner.into(),
            first: first.into(),
            second: second.into(),
            mode,
            campaign: s(&q.campaign_id).into(),
        })
    }
}

struct Batch {
    actor: String,
    users: HashMap<String, Document>,
    campaigns: HashMap<String, String>,
    evidence: Vec<Document>,
    by_sync: HashMap<String, usize>,
    by_key: HashMap<Key, usize>,
}
impl Batch {
    async fn load(
        db: &Database,
        viewer: &Document,
        rates: &[Option<Input>],
    ) -> Result<Self, Error> {
        let actor = text(viewer, "userId");
        let mut ids = vec![actor];
        let mut keys = vec![];
        let mut campaign_ids = vec![];
        for q in rates.iter().flatten() {
            ids.extend([s(&q.from_user_id), s(&q.to_user_id)]);
            if let Some(key) = first_non_blank([s(&q.id), s(&q.display_id)]) {
                keys.push(key)
            }
            if !s(&q.campaign_id).is_empty() {
                campaign_ids.push(mongo_id::value(s(&q.campaign_id)))
            }
        }
        let workspace = viewer.get("workspaceGroupId");
        let ids = distinct_ids(ids);
        let mut users = load_users(db, &ids, true).await?;
        users.retain(|_, u| u.get("workspaceGroupId") == workspace);
        let mut campaigns = HashMap::new();
        if !campaign_ids.is_empty() {
            let mut cursor=db.collection::<Document>("campaigns").find(doc!{"_id":{"$in":campaign_ids},"workspaceGroupId":workspace,"status":"published"}).projection(doc!{"ownerUserId":1}).await?;
            while let Some(c) = cursor.try_next().await? {
                campaigns.insert(rate_id(&c), text(&c, "ownerUserId").to_owned());
            }
        }
        let mut by_sync = HashMap::new();
        let mut by_key = HashMap::new();
        let evidence = super::affinity_calculation::raw_rates(db, &ids, keys).await?;
        for (i, row) in evidence.iter().enumerate() {
            if text(row, "ownerUserId") == actor {
                by_key.insert(Key::stored(row), i);
            }
            let key = text(row, "syncKey");
            if !key.is_empty() {
                by_sync.insert(key.to_owned(), i);
            }
        }
        Ok(Self {
            actor: actor.into(),
            users,
            campaigns,
            evidence,
            by_sync,
            by_key,
        })
    }
    fn normalize(&self, q: &Input, k: &Key, now: &str) -> Option<(Document, f64, String)> {
        let mut key = first_non_blank([s(&q.id), s(&q.display_id)])?;
        if k.owner != self.actor
            || !self.users.contains_key(&k.first)
            || !k.second.is_empty() && !self.users.contains_key(&k.second)
        {
            return None;
        }
        let profile = self.users.get(&k.owner)?;
        if !k.campaign.is_empty() {
            let owner = self.campaigns.get(&k.campaign)?;
            if k.mode != "single" || owner != &k.owner && owner != &k.first {
                return None;
            }
        }
        let mut given = score(q.score_given.unwrap_or_default());
        if given == 0. {
            given = score(q.rate.unwrap_or_default())
        }
        let mut received = score(q.score_received.unwrap_or_default());
        let snapshot = if let Some(detail) = &q.rating_snapshot {
            valid_snapshot(detail, given)?;
            if !k.campaign.is_empty() && text(detail, "profileType") != "campaign" {
                return None;
            }
            Some(
                doc! {"version":1,"criteria":detail.get("criteria"),"profileType":text(detail,"profileType"),"average":number(detail,"average",0.)},
            )
        } else {
            None
        };
        let sync = self.by_sync.get(key).map(|&i| &self.evidence[i]);
        if sync.is_some_and(|row| text(row, "campaignId") != k.campaign) {
            return None;
        }
        let old_owner = sync
            .map(|row| text(row, "ownerUserId"))
            .unwrap_or_default()
            .to_owned();
        let existing = if let Some(stored) = self.by_key.get(k).map(|&i| &self.evidence[i]) {
            if sync.is_some_and(|r| rate_id(r) != rate_id(stored)) {
                key = text(stored, "syncKey")
            }
            Some(stored)
        } else {
            // Only the two participants can reverse a shared single rating.
            if let Some(r) = sync
                && old_owner != k.owner
                && !(k.mode == "single"
                    && text(r, "mode") == "single"
                    && old_owner == k.first
                    && text(r, "relatedUserId") == k.owner)
            {
                return None;
            }
            sync
        };
        let direction = s(&q.display_direction).to_lowercase();
        let mut row=existing.cloned().unwrap_or_else(||{
    let creator=match direction.as_str(){"received"|"mutual" if k.first==k.owner=>&k.second,"received"|"mutual"=>&k.first,_=>&k.owner};
    doc!{"_id":ObjectId::new(),"createdUser":creator,"createdDate":first_non_blank([s(&q.created_at_iso),s(&q.happened_at_iso),s(&q.updated_at_iso),now])}
  });
        let met = row.get_bool("met").unwrap_or(false);
        if met && k.mode == "single" {
            let field = if text(&row, "ownerUserId") == k.owner {
                "scoreReceived"
            } else {
                "scoreGiven"
            };
            received = score(number(&row, field, received))
        }
        let previous = score(number(&row, "scoreGiven", 0.));
        if text(&row, "createdDate").is_empty() {
            row.insert("createdDate", now);
        }
        row.extend(doc!{"syncKey":key,"mode":&k.mode,"ownerUserId":&k.owner,"relatedUserId":&k.first,"updatedUser":&self.actor,"updatedDate":first_non_blank([s(&q.updated_at_iso),now]),"scoreGiven":given,"scoreReceived":received,"met":met||direction=="met"});
        for name in [
            "campaignId",
            "secondaryRelatedUserId",
            "socialContext",
            "bridgeUserId",
            "bridgeCount",
            "ownerLocation",
        ] {
            row.remove(name);
        }
        if !k.second.is_empty() {
            row.insert("secondaryRelatedUserId", &k.second);
        }
        if !k.campaign.is_empty() {
            row.insert("campaignId", &k.campaign);
        }
        if let Ok(coords) = profile.get_document("locationCoordinates") {
            let (lat, lon) = (
                number(coords, "latitude", f64::NAN),
                number(coords, "longitude", f64::NAN),
            );
            if lat.is_finite() && lon.is_finite() {
                row.insert("ownerLocation", doc! {"latitude":lat,"longitude":lon});
            }
        }
        if let Some(d) = q.distance_meters_exact {
            row.insert("distanceMetersExact", d.max(0));
        }
        if met || direction == "met" {
            if !s(&q.event_name).is_empty() {
                row.insert("eventName", s(&q.event_name));
            }
        } else {
            row.remove("eventName");
        }
        let context = s(&q.social_context);
        if k.mode == "single" && context == "friends-in-common" {
            row.insert("socialContext", context);
            let bridge = s(&q.bridge_user_id);
            if !bridge.is_empty() && bridge != k.owner && bridge != k.first {
                row.insert("bridgeUserId", bridge);
            }
            if let Some(n) = q.bridge_count {
                row.insert("bridgeCount", n.max(1));
            }
        } else if k.mode == "pair" && context == "separated-friends" {
            row.insert("socialContext", context);
        }
        let mut details = row
            .get_document("ratingSnapshots")
            .cloned()
            .unwrap_or_default();
        if let Some(value) = snapshot {
            details.insert(&k.owner, value);
        } else {
            details.remove(&k.owner);
        }
        row.insert("ratingSnapshots", details);
        Some((row, previous, old_owner))
    }
}

pub(super) static WRITE: Mutex<()> = Mutex::const_new(());
pub async fn sync_rates(
    outbox: &Outbox<'_>,
    viewer: &Document,
    request: UserRatesSyncRequest,
) -> Result<(UserRatesSyncResponse, i64), Error> {
    let mut result = UserRatesSyncResponse::default();
    let Some(rates) = request.rates.filter(|v| !v.is_empty()) else {
        return Ok((result, 0));
    };
    let lock = WRITE.lock().await;
    let batch = Batch::load(outbox.db, viewer, &rates).await?;
    let mut by_key = HashMap::new();
    let mut rows = vec![];
    let mut previous = vec![];
    let mut owners = vec![batch.actor.clone()];
    let now = iso(OffsetDateTime::now_utc());
    for q in rates.iter().flatten() {
        let Some((key, (row, prior, old))) =
            Key::input(q).and_then(|k| batch.normalize(q, &k, &now).map(|v| (k, v)))
        else {
            if !s(&q.id).is_empty() {
                result.failed_rate_ids.push(s(&q.id).into());
            }
            continue;
        };
        owners.push(old);
        result.synced_rate_ids.push(
            first_non_blank([s(&q.id), text(&row, "syncKey")])
                .unwrap_or_default()
                .into(),
        );
        if let Some(&i) = by_key.get(&key) {
            rows[i] = row
        } else {
            by_key.insert(key, rows.len());
            rows.push(row);
            previous.push(prior);
        }
    }
    if !rows.is_empty() {
        persist(outbox.db, &mut rows, batch.evidence).await?;
        drop(lock);
        finish_ratings(outbox, &rows, &previous, &batch.users, &owners).await?;
    }
    Ok((result, rows.len() as i64))
}
