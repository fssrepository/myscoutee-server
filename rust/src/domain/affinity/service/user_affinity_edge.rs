use super::{
    absolute_affinity::{Multipliers, number, scoring_config_for_key, text},
    pair_rating_projection::{Pair, rating_pair},
};
use crate::domain::{
    affinity::api::campaign_graphs::{Edge, GraphSnapshot},
    platform::service::job_group_scope::workspace_base_ids,
};
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
    error::Result,
};
use myscoutee_base::common::distinct_ids;
use std::collections::{BTreeMap, HashMap};

// The highest weighted observation sets the base. Other evidence adds 15% of its weight.
#[derive(Default)]
struct EvidenceSummary {
    total: f64,
    weight: f64,
    highest: f64,
    counts: HashMap<&'static str, i32>,
}
struct AffinityEvidence<'a> {
    summary: Option<EvidenceSummary>,
    rules: Multipliers<'a>,
    strongest: f64,
    strongest_contribution: f64,
    support: f64,
}

impl AffinityEvidence<'_> {
    fn add(&mut self, row: &Document) {
        let score = number(row, "affinityScore", 0.0).clamp(0.0, 1.0);
        let confidence = number(row, "evidenceConfidence", 1.0).clamp(0.0, 1.0);
        if score == 0.0 || confidence == 0.0 {
            return;
        }
        let mut observe = |key: &'static str, fallback: f64| {
            let weight = self.rules.get(key, fallback) * confidence;
            if weight <= 0.0 {
                return;
            }
            let base = score * weight.min(1.0);
            let contribution = score * weight;
            if let Some(summary) = self.summary.as_mut() {
                summary.total += contribution;
                summary.weight += weight;
                summary.highest = summary.highest.max(score);
                *summary.counts.entry(key).or_default() += 1;
            }
            if base > self.strongest {
                self.support += self.strongest_contribution * 0.15;
                self.strongest = base;
                self.strongest_contribution = contribution;
            } else {
                self.support += contribution * 0.15;
            }
        };
        match text(row, "mode") {
            "pair" if text(row, "socialContext") == "separated-friends" => {
                observe("pairInsideNetwork", 0.7)
            }
            "pair" => observe("pairOutsideNetwork", 0.3),
            _ if row.get_bool("mutuallyRated") == Ok(true) => observe("mutualSingle", 1.0),
            _ => observe("singleOneSided", 0.0),
        }
        if row.get_bool("met") == Ok(true) {
            observe("met", 0.5)
        }
    }
}

async fn evidence_rules(
    db: &Database,
    owners: &[String],
) -> Result<HashMap<String, std::sync::Arc<Document>>> {
    let mut users = db
        .collection::<Document>("users")
        .find(doc! {"userId":{"$in":owners}})
        .projection(doc! {"userId":1,"workspaceGroupId":1})
        .await?;
    let spaces = workspace_base_ids(db).await?;
    let mut keys = HashMap::new();
    while let Some(u) = users.try_next().await? {
        if let Some(key) = spaces.get(text(&u, "workspaceGroupId")) {
            keys.insert(text(&u, "userId").to_owned(), key.as_str());
        }
    }
    let mut by_key = HashMap::new();
    let mut by_owner = HashMap::new();
    for id in owners {
        let key = keys.get(id).copied().unwrap_or("default");
        if !by_key.contains_key(key) {
            let config = scoring_config_for_key(db, key, doc! {"evidence":1}).await?;
            by_key.insert(
                key,
                std::sync::Arc::new(config.get_document("evidence").cloned().unwrap_or_default()),
            );
        }
        by_owner.insert(id.clone(), by_key[key].clone());
    }
    Ok(by_owner)
}

pub async fn campaign_graphs(
    db: &Database,
    ids: &[String],
) -> Result<HashMap<String, GraphSnapshot>> {
    let mut graphs = HashMap::<String, GraphSnapshot>::new();
    if ids.is_empty() {
        return Ok(graphs);
    }
    let rows:Vec<Document>=db.collection::<Document>("userRates").find(doc!{"campaignId":{"$in":ids}}).projection(doc!{"campaignId":1,"ownerUserId":1,"relatedUserId":1,"secondaryRelatedUserId":1,"aggregated":1,"mode":1,"socialContext":1,"affinityScore":1,"evidenceConfidence":1,"mutuallyRated":1,"met":1}).await?.try_collect().await?;
    if rows.is_empty() {
        return Ok(graphs);
    }
    let owners = distinct_ids(rows.iter().map(|r| text(r, "ownerUserId")));
    let configs = evidence_rules(db, &owners).await?;
    let empty = Document::new();
    let mut pairs = HashMap::<String, BTreeMap<Pair, AffinityEvidence>>::new();
    for row in &rows {
        let id = text(row, "campaignId");
        let owner = text(row, "ownerUserId");
        let graph = graphs.entry(id.to_owned()).or_default();
        graph
            .users
            .extend([owner.to_owned(), text(row, "relatedUserId").to_owned()]);
        if row.get_bool("aggregated") == Ok(true) || !matches!(text(row, "mode"), "single" | "pair")
        {
            continue;
        }
        let Some(pair) = rating_pair(row) else {
            continue;
        };
        pairs
            .entry(id.to_owned())
            .or_default()
            .entry(pair)
            .or_insert_with(|| AffinityEvidence {
                rules: Multipliers(configs.get(owner).map(|d| d.as_ref()).unwrap_or(&empty)),
                strongest: 0.0,
                summary: None,
                strongest_contribution: 0.0,
                support: 0.0,
            })
            .add(row);
    }
    for (id, graph) in &mut graphs {
        for ((left, right), ev) in pairs.remove(id).unwrap_or_default() {
            let weight = (ev.strongest + ev.support).min(1.0);
            if weight > 0.0 {
                graph.users.extend([left.clone(), right.clone()]);
                graph.edges.push(Edge {
                    left,
                    right,
                    weight,
                });
            }
        }
        graph.users = distinct_ids(graph.users.iter().map(String::as_str));
    }
    Ok(graphs)
}

pub async fn relevant_graph(db: &Database, required: &[String]) -> Result<GraphSnapshot> {
    let mut graph = GraphSnapshot {
        users: required.to_vec(),
        edges: vec![],
    };
    let mut rows = relevant_edges(db, required, false).await?;
    while let Some(row) = rows.try_next().await? {
        let left = text(&row, "leftUserId");
        let right = text(&row, "rightUserId");
        graph.users.extend([left.to_owned(), right.to_owned()]);
        let weight = number(&row, "edgeWeight", 0.0);
        if weight > 0.0 && !left.is_empty() && !right.is_empty() && left != right {
            graph.edges.push(Edge {
                left: left.into(),
                right: right.into(),
                weight,
            });
        }
    }
    graph.users = distinct_ids(graph.users.iter().map(String::as_str));
    Ok(graph)
}
async fn relevant_edges(
    db: &Database,
    required: &[String],
    include_score: bool,
) -> Result<mongodb::Cursor<Document>> {
    let filter = if required.is_empty() {
        doc! {}
    } else {
        doc! {"$or":[{"leftUserId":{"$in":required}},{"rightUserId":{"$in":required}}]}
    };
    let mut fields = doc! {"leftUserId":1,"rightUserId":1,"edgeWeight":1};
    if include_score {
        fields.insert("affinityScore", 1);
    }
    db.collection::<Document>("userAffinityEdges")
        .find(filter)
        .projection(fields)
        .await
}

pub async fn viewer_weights(db: &Database, uid: &str) -> Result<HashMap<String, f64>> {
    let mut rows = relevant_edges(db, &[uid.to_owned()], true).await?;
    let mut weights = HashMap::<String, f64>::new();
    while let Some(row) = rows.try_next().await? {
        let left = text(&row, "leftUserId");
        let other = if left == uid {
            text(&row, "rightUserId")
        } else {
            left
        };
        if other.is_empty() || other == uid {
            continue;
        }
        let mut w = number(&row, "edgeWeight", 0.);
        if w <= 0. {
            w = number(&row, "affinityScore", 0.);
        }
        if w > 0. {
            let entry = weights.entry(other.to_owned()).or_default();
            *entry = entry.max(w.min(1.));
        }
    }
    Ok(weights)
}

pub(super) async fn recompute_rating_edges(db: &Database, rates: &[Document]) -> Result<()> {
    let mut affected = BTreeMap::<Pair, Vec<Document>>::new();
    for r in rates {
        if r.get_bool("aggregated") == Ok(true) || !matches!(text(r, "mode"), "single" | "pair") {
            continue;
        }
        if let Some(k) = rating_pair(r) {
            affected.entry(k).or_default();
        }
    }
    if affected.is_empty() {
        return Ok(());
    }
    // Read both directions of the exact pairs, including non-campaign votes.
    let keys: Vec<_> = affected.keys().cloned().collect();
    for chunk in keys.chunks(128) {
        let mut cases = vec![];
        for (left, right) in chunk {
            for (a, b) in [(left, right), (right, left)] {
                cases.push(doc! {"mode":"single","ownerUserId":a,"relatedUserId":b});
                cases.push(doc! {"mode":"pair","relatedUserId":a,"secondaryRelatedUserId":b});
            }
        }
        let mut cursor = db
            .collection::<Document>("userRates")
            .find(doc! {"aggregated":{"$ne":true},"$or":cases})
            .await?;
        while let Some(r) = cursor.try_next().await? {
            if let Some(k) = rating_pair(&r)
                && let Some(rows) = affected.get_mut(&k)
            {
                rows.push(r);
            }
        }
    }
    write_rating_edges(db, affected).await
}
// The synchronous writer already has all votes for each affected pair.
pub(super) async fn write_rating_edges(
    db: &Database,
    mut affected: BTreeMap<Pair, Vec<Document>>,
) -> Result<()> {
    use mongodb::options::{DeleteOneModel, UpdateOneModel, WriteModel};
    if affected.is_empty() {
        return Ok(());
    }
    let owners = distinct_ids(affected.keys().map(|(a, _)| a.as_str()));
    let configs = evidence_rules(db, &owners).await?;
    for rows in affected.values_mut() {
        rows.sort_by(|a, b| text(a, "updatedDate").cmp(text(b, "updatedDate")));
    }
    let summaries = super::campaign_rating_projection::project(db, &affected).await?;
    let now = myscoutee_base::common::iso(time::OffsetDateTime::now_utc());
    let ns = db.collection::<Document>("userAffinityEdges").namespace();
    let mut writes: Vec<WriteModel> = vec![];
    let empty = Document::new();
    for (key @ (a, b), rows) in &affected {
        let mut ev = AffinityEvidence {
            rules: Multipliers(configs.get(a).map(|d| d.as_ref()).unwrap_or(&empty)),
            strongest: 0.,
            strongest_contribution: 0.,
            support: 0.,
            summary: Some(EvidenceSummary::default()),
        };
        for r in rows {
            if !summaries.contains_key(key) || text(r, "mode") != "single" {
                ev.add(r);
            }
        }
        if let Some(r) = summaries.get(key) {
            ev.add(r);
        }
        let filter = doc! {"pairKey":format!("{a}:{b}")};
        let summary = ev.summary.unwrap_or_default();
        if summary.weight <= 0. {
            writes.push(
                DeleteOneModel::builder()
                    .namespace(ns.clone())
                    .filter(filter)
                    .build()
                    .into(),
            );
            continue;
        }
        let mut details =
            doc! {"totalMultiplier":summary.weight,"strongestAffinityScore":summary.highest};
        for key in [
            "mutualSingle",
            "singleOneSided",
            "pairOutsideNetwork",
            "pairInsideNetwork",
            "met",
        ] {
            details.insert(
                format!("{key}Count"),
                summary.counts.get(key).copied().unwrap_or_default(),
            );
        }
        let values = doc! {"leftUserId":a,"rightUserId":b,"updatedDate":&now,"affinityScore":summary.total/summary.weight,"edgeWeight":(ev.strongest+ev.support).min(1.),"evidence":details};
        writes.push(
            UpdateOneModel::builder()
                .namespace(ns.clone())
                .filter(filter)
                .update(doc! {"$set":values})
                .upsert(true)
                .build()
                .into(),
        );
    }
    db.client().bulk_write(writes).ordered(false).await?;
    Ok(())
}
