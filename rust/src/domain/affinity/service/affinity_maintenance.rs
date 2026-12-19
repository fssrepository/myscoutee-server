use super::{
    absolute_affinity::{
        ParticipantScore, number, score_asset, score_asset_owner, score_event, score_people, text,
    },
    affinity_calculation::apply_affinity,
    user_affinity_edge::recompute_rating_edges,
};
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
    error::Result,
    options::{UpdateOneModel, WriteModel},
};
use myscoutee_base::common::distinct_ids;
use std::collections::{HashMap, HashSet};

pub(super) struct Maintenance<'a> {
    pub db: &'a Database,
    pub cfg: &'a Document,
    pub scope: &'a Document,
}
const EPS: f64 = 0.000001;
type People = HashMap<String, ParticipantScore>;

fn snapshot(row: &Document) -> Document {
    let mut q = doc! {"_id":row.get("_id")};
    if !text(row, "updatedDate").is_empty() {
        q.insert("updatedDate", row.get("updatedDate"));
    }
    q
}
fn change(db: &Database, collection: &str, filter: Document, fields: Document) -> WriteModel {
    UpdateOneModel::builder()
        .namespace(db.collection::<Document>(collection).namespace())
        .filter(filter)
        .update(doc! {"$set":fields})
        .build()
        .into()
}
async fn bulk(db: &Database, writes: Vec<WriteModel>) -> Result<i64> {
    if writes.is_empty() {
        return Ok(0);
    }
    Ok(db
        .client()
        .bulk_write(writes)
        .ordered(false)
        .await?
        .matched_count)
}

impl Maintenance<'_> {
    async fn update_scores(
        &self,
        collection: &str,
        key: &str,
        rows: &[Document],
        eval: impl Fn(&Document) -> (f64, f64),
    ) -> Result<Vec<String>> {
        let mut writes = vec![];
        let mut changed = vec![];
        for row in rows {
            let (a, b) = eval(row);
            if (number(row, "affinity", 0.) - a).abs() <= EPS
                && (number(row, "boost", 0.) - b).abs() <= EPS
            {
                continue;
            }
            writes.push(change(
                self.db,
                collection,
                snapshot(row),
                doc! {"affinity":a,"boost":b},
            ));
            changed.push(row);
        }
        if bulk(self.db, writes).await? == changed.len() as i64 {
            return Ok(vec![]);
        }
        // Only concurrent edits need a second read. Keep updatedDate under the editor's control.
        let mut versions: HashMap<_, _> = changed
            .into_iter()
            .filter_map(|row| Some((row.get("_id")?.to_string(), row)))
            .collect();
        let ids: Vec<_> = versions
            .values()
            .filter_map(|r| r.get("_id").cloned())
            .collect();
        let mut latest = self
            .db
            .collection::<Document>(collection)
            .find(doc! {"_id":{"$in":ids}})
            .projection(doc! {"updatedDate":1})
            .await?;
        while let Some(row) = latest.try_next().await? {
            if let Some(id) = row.get("_id") {
                let id = id.to_string();
                if versions
                    .get(&id)
                    .is_some_and(|r| r.get("updatedDate") == row.get("updatedDate"))
                {
                    versions.remove(&id);
                }
            }
        }
        Ok(distinct_ids(versions.values().map(|r| text(r, key))))
    }

    pub async fn events(&self, ids: &[String], users: Option<&People>) -> Result<Vec<String>> {
        let mut filter = doc! {"workspaceGroupId":self.scope};
        if users.is_none() {
            if ids.is_empty() {
                return Ok(vec![]);
            }
            filter.insert("sourceId", doc! {"$in":ids});
        }
        let events: Vec<Document> = self
            .db
            .collection::<Document>("events")
            .find(filter)
            .projection(event_score_fields())
            .await?
            .try_collect()
            .await?;
        if events.is_empty() {
            return Ok(vec![]);
        }
        let sources = distinct_ids(events.iter().map(|r| text(r, "sourceId")));
        let mut members = self
            .db
            .collection::<Document>("activityMembers")
            .find(doc! {"ownerType":"event","ownerId":{"$in":sources},"status":"accepted"})
            .projection(doc! {"ownerId":1,"userId":1})
            .await?;
        let mut by_event = HashMap::<String, Vec<String>>::new();
        while let Some(p) = members.try_next().await? {
            by_event
                .entry(text(&p, "ownerId").to_owned())
                .or_default()
                .push(text(&p, "userId").to_owned());
        }
        let loaded;
        let users = if let Some(users) = users {
            users
        } else {
            let ids = distinct_ids(
                events
                    .iter()
                    .map(|r| text(r, "creatorUserId"))
                    .chain(by_event.values().flatten().map(String::as_str)),
            );
            loaded = score_people(self.db, self.cfg, &ids, None).await?;
            &loaded
        };
        self.update_scores("events", "sourceId", &events, |row| {
            let members = by_event
                .get(text(row, "sourceId"))
                .into_iter()
                .flatten()
                .map(String::as_str);
            let ids = distinct_ids(std::iter::once(text(row, "creatorUserId")).chain(members));
            score_event(self.cfg, row, &ids, users)
        })
        .await
    }

    pub async fn assets(&self, ids: &[String], users: Option<&People>) -> Result<Vec<String>> {
        if ids.is_empty() {
            return Ok(vec![]);
        }
        let key = if users.is_some() {
            "ownerUserId"
        } else {
            "assetId"
        };
        let assets: Vec<Document> = self
            .db
            .collection::<Document>("assets")
            .find(doc! {key:{"$in":ids}})
            .projection(asset_score_fields())
            .await?
            .try_collect()
            .await?;
        if assets.is_empty() {
            return Ok(vec![]);
        }
        let mut owners = HashMap::new();
        if users.is_none() {
            let ids = distinct_ids(assets.iter().map(|r| text(r, "ownerUserId")));
            let mut profiles = self
                .db
                .collection::<Document>("users")
                .find(doc! {"userId":{"$in":ids}})
                .projection(doc! {"userId":1,"affinity":1,"impressions.host":1})
                .await?;
            while let Some(u) = profiles.try_next().await? {
                owners.insert(text(&u, "userId").to_owned(), u);
            }
        }
        self.update_scores("assets", "assetId", &assets, |row| {
            let id = text(row, "ownerUserId");
            if let Some(u) = users.and_then(|m| m.get(id)) {
                score_asset_owner(self.cfg, row, u.affinity, u.host)
            } else {
                score_asset(self.cfg, row, owners.get(id))
            }
        })
        .await
    }

    pub async fn people(&self, ids: &[String], all: bool) -> Result<People> {
        let users = score_people(self.db, self.cfg, ids, all.then_some(self.scope)).await?;
        if users.is_empty() {
            return Ok(users);
        }
        let mut writes = vec![];
        for (id, p) in &users {
            if (p.affinity - p.previous).abs() > EPS {
                writes.push(change(
                    self.db,
                    "users",
                    doc! {"userId":id},
                    doc! {"affinity":p.affinity},
                ));
            }
        }
        bulk(self.db, writes).await?;
        let owners: Vec<_> = users.keys().cloned().collect();
        let mut rates = vec![];
        for batch in owners.chunks(1000) {
            let q = if all {
                doc! {"ownerUserId":{"$in":batch}}
            } else {
                doc! {"aggregated":{"$ne":true},"$or":[{"ownerUserId":{"$in":batch}},{"relatedUserId":{"$in":batch}},{"secondaryRelatedUserId":{"$in":batch}}]}
            };
            let mut rows = self.db.collection::<Document>("userRates").find(q).await?;
            while let Some(row) = rows.try_next().await? {
                rates.push(row);
            }
        }
        if !rates.is_empty() {
            self.rates(&mut rates, &owners, all).await?;
        }
        Ok(users)
    }

    async fn rates(&self, rates: &mut [Document], owners: &[String], all: bool) -> Result<()> {
        let before: Vec<_> = rates.iter().map(rate_fields).collect();
        let evidence = missing_votes(self.db, rates, owners, all).await?;
        apply_affinity(self.db, rates, &evidence).await?;
        let mut writes = vec![];
        for (old, row) in before.into_iter().zip(rates.iter()) {
            if !row.contains_key("_id") {
                continue;
            }
            let next = rate_fields(row);
            if old.iter().all(|(k, v)| {
                Some(v) == next.get(k)
                    || (number(&old, k, f64::NAN) - number(&next, k, f64::NAN)).abs() <= EPS
            }) {
                continue;
            }
            writes.push(change(self.db, "userRates", snapshot(row), next));
        }
        bulk(self.db, writes).await?;
        recompute_rating_edges(self.db, rates).await
    }
}
fn rate_fields(row: &Document) -> Document {
    doc! {"affinityScore":row.get("affinityScore"),"evidenceConfidence":row.get("evidenceConfidence"),"scoreReceived":row.get("scoreReceived"),"mutuallyRated":row.get("mutuallyRated")}
}

// Votes involving a changed user are already present. Fetch only missing directions.
async fn missing_votes(
    db: &Database,
    rates: &[Document],
    owners: &[String],
    all: bool,
) -> Result<Vec<Document>> {
    let present: HashSet<_> = owners.iter().map(String::as_str).collect();
    let mut missing = HashSet::new();
    for r in rates {
        let owner = text(r, "ownerUserId");
        for id in [text(r, "relatedUserId"), text(r, "secondaryRelatedUserId")] {
            if id.is_empty()
                || owner.is_empty()
                || owner == id
                || !all && (present.contains(id) || present.contains(owner))
            {
                continue;
            }
            if !present.contains(id) {
                missing.insert((id, owner));
            }
            if !present.contains(owner) {
                missing.insert((owner, id));
            }
        }
    }
    let mut evidence = vec![];
    for batch in missing.into_iter().collect::<Vec<_>>().chunks(256) {
        let cases: Vec<_> = batch
            .iter()
            .map(|&(a, b)| doc! {"ownerUserId":a,"relatedUserId":b})
            .collect();
        let mut rows = db
            .collection::<Document>("userRates")
            .find(doc! {"mode":"single","aggregated":{"$ne":true},"$or":cases})
            .await?;
        while let Some(row) = rows.try_next().await? {
            evidence.push(row);
        }
    }
    Ok(evidence)
}

fn event_score_fields() -> Document {
    doc! {"sourceId":1,"creatorUserId":1,"title":1,"subtitle":1,"visibility":1,"blindMode":1,"location":1,"frequency":1,"creatorCity":1,"creatorGender":1,"topics":1,"subEvents.name":1,"subEvents.location":1,"acceptedMembers":1,"pendingMembers":1,"capacityTotal":1,"rating":1,"startAtIso":1,"updatedDate":1,"createdDate":1,"affinity":1,"boost":1}
}

fn asset_score_fields() -> Document {
    doc! {"assetId":1,"ownerUserId":1,"type":1,"title":1,"subtitle":1,"category":1,"city":1,"visibility":1,"details":1,"routes":1,"policies.title":1,"policies.description":1,"policies.required":1,"requests.status":1,"capacityTotal":1,"quantity":1,"updatedDate":1,"createdDate":1,"affinity":1,"boost":1}
}
