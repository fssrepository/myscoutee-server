use super::super::api::rating_profiles::activity_rate_visible;
use super::home_user_profile::text;
use crate::domain::affinity::service::user_affinity_edge::viewer_weights;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
    error::Result,
};
use myscoutee_base::{
    common::util::{first_non_blank, sortable_date},
    domain::accounts::{count, profile_strings, repository::queries::relevant_friendships},
};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub(super) struct GameStack {
    pub viewer: String,
    pub users: HashMap<String, Document>,
    pub neighbors: HashMap<String, HashSet<String>>,
    pub events: HashMap<String, String>,
    pub rated: HashSet<String>,
    pub pairs: HashSet<String>,
    pub latest: HashMap<String, i64>,
    pub weights: HashMap<String, f64>,
}
pub(super) fn game_pair(a: &str, b: &str) -> String {
    if a > b {
        format!("{b}:{a}")
    } else {
        format!("{a}:{b}")
    }
}
fn current(u: &Document) -> bool {
    count(u, "homeGameRateProjectionVersion") == 1
        && ["homeGameRatedUserIds", "homeGameRatedPairKeys"]
            .into_iter()
            .all(|k| !matches!(u.get(k), None | Some(Bson::Null)))
}

fn fields(viewer: &str) -> Document {
    let mut fields = doc! {"_id":0};
    for key in "userId status profileStatus operator name age images gender city locationCoordinates affinity height physique languages horoscope traitLabel profileDetails homeGameRateProjectionVersion homeGameLastRateActivityMs initials partitionKey previousProfileStatus deletedAtIso headline about completion birthday statusText hostTier profileFormVersion activities paymentRefundsPending contactRequestsPending".split_whitespace(){fields.insert(key,1);}
    // Keep the viewer's exclusions, and only presence flags for the other profiles.
    for key in ["homeGameRatedUserIds", "homeGameRatedPairKeys"] {
        let path = format!("${key}");
        fields.insert(key,doc!{"$cond":[{"$eq":["$userId",{"$literal":viewer}]},&path,{"$cond":[{"$isArray":&path},true,null]}]});
    }
    fields
}
impl GameStack {
    pub async fn load(db: &Database, viewer: &Document, single: bool) -> Result<Self> {
        let id = text(viewer, "userId");
        let mut s = Self {
            viewer: id.into(),
            ..Default::default()
        };
        if id.is_empty() {
            return Ok(s);
        }
        let query = doc! {"workspaceGroupId":viewer.get("workspaceGroupId").cloned().unwrap_or(Bson::Null),"profileStatus":{"$in":["public","friends only"]}};
        let mut rows = db
            .collection::<Document>("users")
            .find(query)
            .projection(fields(id))
            .await?;
        let mut ids = Vec::new();
        let mut projected = true;
        while let Some(u) = rows.try_next().await? {
            if !activity_rate_visible(&u) {
                continue;
            }
            let uid = text(&u, "userId").to_owned();
            projected &= current(&u);
            s.latest.insert(
                uid.clone(),
                super::realtime_cursor::decimal(u.get("homeGameLastRateActivityMs")) as i64,
            );
            s.neighbors.insert(uid.clone(), HashSet::new());
            ids.push(uid.clone());
            s.users.insert(uid, u);
        }
        if s.users
            .get(id)
            .is_none_or(|u| text(u, "profileStatus") != "public")
        {
            return Ok(s);
        }
        let mut times = HashMap::new();
        for edge in relevant_friendships(db, &ids).await? {
            let (a, b) = (edge.left_user_id.trim(), edge.right_user_id.trim());
            if a == b || !s.users.contains_key(a) || !s.users.contains_key(b) {
                continue;
            }
            s.neighbors
                .entry(a.to_owned())
                .or_default()
                .insert(b.to_owned());
            s.neighbors
                .entry(b.to_owned())
                .or_default()
                .insert(a.to_owned());
            let key = game_pair(a, b);
            let when = edge
                .last_met_at
                .map(|d| d.timestamp_millis())
                .unwrap_or_default();
            let name = edge.last_event_name.trim();
            if !name.is_empty() && times.get(&key).is_none_or(|&prev| when >= prev) {
                times.insert(key.clone(), when);
                s.events.insert(key, name.to_owned());
            }
        }
        s.exclusions(db).await?;
        if single {
            s.weights = viewer_weights(db, id).await?;
            s.activity(db, &ids, projected).await?;
        }
        Ok(s)
    }
    async fn exclusions(&mut self, db: &Database) -> Result<()> {
        let viewer = &self.users[&self.viewer];
        if current(viewer) {
            self.rated
                .extend(profile_strings(viewer, "homeGameRatedUserIds"));
            for raw in profile_strings(viewer, "homeGameRatedPairKeys") {
                if let Some((a, b)) = raw.split_once(':')
                    && !a.is_empty()
                    && !b.is_empty()
                {
                    self.pairs.insert(game_pair(a.trim(), b.trim()));
                }
            }
            return Ok(());
        }
        let q = doc! {"ownerUserId":&self.viewer,"$or":[{"met":true},{"scoreGiven":{"$gt":0}}]};
        let mut rates = db
            .collection::<Document>("userRates")
            .find(q)
            .projection(doc! {"mode":1,"relatedUserId":1,"secondaryRelatedUserId":1})
            .await?;
        while let Some(r) = rates.try_next().await? {
            let (a, b) = (
                text(&r, "relatedUserId"),
                text(&r, "secondaryRelatedUserId"),
            );
            for id in [a, b] {
                if !id.is_empty() {
                    self.rated.insert(id.into());
                }
            }
            if text(&r, "mode") == "pair" && !a.is_empty() && !b.is_empty() && a != b {
                self.pairs.insert(game_pair(a, b));
            }
        }
        Ok(())
    }
    fn remember(&mut self, id: &str, ms: i64) {
        if let Some(latest) = self.latest.get_mut(id) {
            *latest = ms.max(*latest);
        }
    }
    async fn activity(&mut self, db: &Database, ids: &[String], projected: bool) -> Result<()> {
        if !projected {
            self.latest.values_mut().for_each(|ms| *ms = 0);
            let q = doc! {"aggregated":{"$ne":true},"$or":[{"ownerUserId":{"$in":ids}},{"relatedUserId":{"$in":ids}},{"secondaryRelatedUserId":{"$in":ids}}]};
            let mut rates=db.collection::<Document>("userRates").find(q).projection(doc!{"_id":0,"ownerUserId":1,"relatedUserId":1,"secondaryRelatedUserId":1,"updatedDate":1,"createdDate":1}).await?;
            while let Some(r) = rates.try_next().await? {
                let ms = activity_ms(&r, &["updatedDate", "createdDate"]);
                for key in ["ownerUserId", "relatedUserId", "secondaryRelatedUserId"] {
                    self.remember(text(&r, key), ms);
                }
            }
        }
        let mut events=db.collection::<Document>("events").find(doc!{"acceptedMemberUserIds.0":{"$exists":true}}).projection(doc!{"_id":0,"acceptedMemberUserIds":1,"startAtIso":1,"updatedDate":1,"createdDate":1,"endAtIso":1}).await?;
        let mut found = false;
        while let Some(e) = events.try_next().await? {
            found = true;
            let ms = activity_ms(
                &e,
                &["startAtIso", "updatedDate", "createdDate", "endAtIso"],
            );
            for id in profile_strings(&e, "acceptedMemberUserIds") {
                self.remember(&id, ms)
            }
        }
        if !found {
            let mut members = db
                .collection::<Document>("activityMembers")
                .find(doc! {"userId":{"$in":ids}})
                .projection(
                    doc! {"_id":0,"userId":1,"actionAtIso":1,"updatedDate":1,"createdDate":1},
                )
                .await?;
            while let Some(m) = members.try_next().await? {
                self.remember(
                    text(&m, "userId"),
                    activity_ms(&m, &["actionAtIso", "updatedDate", "createdDate"]),
                );
            }
        }
        Ok(())
    }
}

fn activity_ms(row: &Document, keys: &[&str]) -> i64 {
    first_non_blank(keys.iter().map(|k| text(row, k)))
        .map(sortable_date)
        .unwrap_or_default()
}
