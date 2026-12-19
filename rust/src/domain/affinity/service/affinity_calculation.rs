use super::{
    absolute_affinity::{number, scoring_config_for_key, text},
    affinity_signals::{Config, Signals, confidence, harmonic},
    pair_rating_projection::{Pair, rating_pair},
    user_rates::{load_users, score},
};
use crate::domain::platform::service::job_group_scope::workspace_base_ids;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
    error::Result,
};
use myscoutee_base::common::distinct_ids;
use std::collections::HashMap;

pub(super) fn participants(rates: &[Document]) -> Vec<String> {
    distinct_ids(rates.iter().flat_map(|r| {
        [
            text(r, "ownerUserId"),
            text(r, "relatedUserId"),
            text(r, "secondaryRelatedUserId"),
        ]
    }))
}
pub(super) async fn raw_rates(
    db: &Database,
    ids: &[String],
    keys: Vec<&str>,
) -> Result<Vec<Document>> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    // A pair vote may have an outside voter. Only the two subjects must be in the batch.
    let mut cases = vec![
        doc! {"mode":"single","ownerUserId":{"$in":ids},"relatedUserId":{"$in":ids}},
        doc! {"mode":"pair","relatedUserId":{"$in":ids},"secondaryRelatedUserId":{"$in":ids}},
    ];
    if !keys.is_empty() {
        cases.push(doc! {"syncKey":{"$in":keys}});
    }
    db.collection::<Document>("userRates")
        .find(doc! {"aggregated":{"$ne":true},"$or":cases})
        .await?
        .try_collect()
        .await
}

struct Inputs {
    users: HashMap<String, Document>,
    experiences: HashMap<String, Document>,
    evidence: HashMap<Pair, Vec<Document>>,
}

fn same(a: &Document, b: &Document) -> bool {
    a.contains_key("_id") && a.get("_id") == b.get("_id")
        || !text(a, "syncKey").is_empty()
            && text(a, "syncKey").eq_ignore_ascii_case(text(b, "syncKey"))
}
fn given(r: &Document) -> f64 {
    score(number(r, "scoreGiven", 0.))
}
fn received(r: &Document) -> f64 {
    score(number(r, "scoreReceived", 0.))
}
impl Inputs {
    fn compatibility(&self, c: &Config<'_>, s: &mut Signals, a: &str, b: &str) {
        if let (Some(left), Some(right)) = (self.users.get(a), self.users.get(b)) {
            c.compatibility(
                s,
                left,
                right,
                self.experiences.get(a),
                self.experiences.get(b),
            )
        }
    }
    fn reciprocal(&self, row: &Document) -> Option<f64> {
        let mut best: Option<&Document> = None;
        for r in self.evidence.get(&rating_pair(row)?)? {
            if !same(row, r)
                && text(r, "ownerUserId") == text(row, "relatedUserId")
                && text(r, "relatedUserId") == text(row, "ownerUserId")
                && text(r, "campaignId").eq_ignore_ascii_case(text(row, "campaignId"))
                && given(r) > 0.
                && best.is_none_or(|old| text(r, "updatedDate") > text(old, "updatedDate"))
            {
                best = Some(r)
            }
        }
        best.map(given)
    }
    fn owner_signal(
        &self,
        c: &Config<'_>,
        row: &Document,
        owner: &str,
        other: &str,
    ) -> Option<f64> {
        let mut compatibility = Signals::default();
        self.compatibility(c, &mut compatibility, owner, other);
        let mut combined = Signals::default();
        combined.add(compatibility.mean(), 1.);
        let key = rating_pair(&doc! {"ownerUserId":owner,"relatedUserId":other});
        if let Some(rows) = key.and_then(|k| self.evidence.get(&k)) {
            let best = rows
                .iter()
                .filter(|r| !same(row, r))
                .filter_map(|r| {
                    let affinity = number(r, "affinityScore", 0.);
                    if affinity > 0. {
                        return Some(affinity);
                    }
                    let (a, b) = (given(r) / 10., received(r) / 10.);
                    if a > 0. && b > 0. {
                        harmonic([Some(a), Some(b)])
                    } else {
                        (a.max(b) > 0.).then_some(a.max(b) / 2.)
                    }
                })
                .max_by(f64::total_cmp);
            combined.add(best, 1.);
        }
        combined.mean()
    }
    fn calculate(&self, row: &mut Document, c: &Config<'_>) {
        let pair = text(row, "mode") == "pair";
        let inside = text(row, "socialContext") == "separated-friends";
        if !pair && let Some(n) = self.reciprocal(row) {
            row.insert("scoreReceived", n);
        }
        let (g, r) = (given(row), received(row));
        let mutual = !pair && g > 0. && r > 0.;
        row.insert("mutuallyRated", mutual);
        let (owner, a, b) = (
            text(row, "ownerUserId"),
            text(row, "relatedUserId"),
            text(row, "secondaryRelatedUserId"),
        );
        let mut s = Signals::default();
        let mut confidences = Signals::default();
        if g > 0. {
            match (pair, inside, mutual) {
                (true, true, _) => s.add(Some(g / 10.), c.rating.get("pairInsideNetwork", 5.)),
                (true, false, _) => s.add(Some(g / 10.), c.rating.get("pairOutsideNetwork", 2.)),
                (_, _, true) => s.add(
                    harmonic([Some(g / 10.), Some(r / 10.)]),
                    c.rating.get("singleMutual", 10.),
                ),
                _ => s.add(Some(g / 10.), c.rating.get("singleOneSided", 2.)),
            }
        }
        let user_confidence = |id: &str| self.users.get(id).and_then(confidence);
        if pair {
            self.compatibility(c, &mut s, a, b);
            if inside {
                s.add(
                    harmonic([
                        self.owner_signal(c, row, owner, a),
                        self.owner_signal(c, row, owner, b),
                    ]),
                    c.owner_context,
                )
            }
            confidences.add(user_confidence(a), 1.);
            confidences.add(user_confidence(b), 1.);
            if inside {
                confidences.add(user_confidence(owner), 1.)
            }
        } else {
            self.compatibility(c, &mut s, owner, a);
            confidences.add(user_confidence(owner), 1.);
            confidences.add(user_confidence(a), 1.);
        }
        row.insert("affinityScore", s.mean().unwrap_or_default());
        row.insert("evidenceConfidence", confidences.mean().unwrap_or(1.));
    }
}

// Reuse the same evidence for pair projections and affinity calculation.
pub(super) async fn apply_affinity(
    db: &Database,
    rates: &mut [Document],
    evidence: &[Document],
) -> Result<HashMap<String, Document>> {
    if rates.is_empty() {
        return Ok(HashMap::new());
    }
    let ids = participants(rates);
    let users = load_users(db, &ids, false).await?;
    let mut records = db
        .collection::<Document>("userExperienceProfiles")
        .find(doc! {"userId":{"$in":&ids}})
        .await?;
    let mut inputs = Inputs {
        users,
        experiences: HashMap::new(),
        evidence: HashMap::new(),
    };
    while let Some(row) = records.try_next().await? {
        inputs
            .experiences
            .insert(text(&row, "userId").to_owned(), row);
    }
    let mut pending = Vec::new();
    for (i, r) in evidence.iter().chain(rates.iter()).enumerate() {
        let mut entry = None;
        if text(r, "mode") == "single"
            && let Some(key) = rating_pair(r)
        {
            let rows = inputs.evidence.entry(key.clone()).or_default();
            entry = Some((key, rows.len()));
            rows.push(r.clone());
        }
        if i >= evidence.len() {
            pending.push(entry)
        }
    }
    let spaces = workspace_base_ids(db).await?;
    let key = |owner: &str| {
        inputs
            .users
            .get(owner)
            .and_then(|u| spaces.get(text(u, "workspaceGroupId")))
            .map(String::as_str)
            .unwrap_or("default")
    };
    let mut rules = HashMap::new();
    for row in rates.iter() {
        let k = key(text(row, "ownerUserId"));
        if !rules.contains_key(k) {
            let cfg=scoring_config_for_key(db,k,doc!{"rating":1,"profileRules":1,"impressionRules":1,"distance":1,"ownerContext":1}).await?;
            rules.insert(k, cfg);
        }
    }
    let empty = Document::new();
    let configs: HashMap<_, _> = rules
        .iter()
        .map(|(key, cfg)| (*key, Config::new(cfg, &empty)))
        .collect();
    for (row, entry) in rates.iter_mut().zip(pending) {
        inputs.calculate(row, &configs[key(text(row, "ownerUserId"))]);
        if let Some((pair, i)) = entry
            && let Some(rows) = inputs.evidence.get_mut(&pair)
        {
            rows[i] = row.clone()
        }
    }
    Ok(inputs.users)
}
