use super::absolute_affinity::{number, text};
use crate::domain::accounts::repository::profile_statistics::ProfileStatistics;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
    error::Result,
};
use myscoutee_base::common::parse_instant;
use std::collections::{HashMap, HashSet};
use time::{Duration, OffsetDateTime, UtcOffset};
type Counts = HashMap<String, i64>;
pub struct GraphScience {
    pub health: i64,
    pub label: String,
    pub insight: String,
    pub metrics: Counts,
    pub bridges: Counts,
    pub communities: Counts,
    pub signals: Counts,
    pub daily: HashMap<String, Counts>,
}
#[derive(Default)]
struct Link {
    left: usize,
    right: usize,
    weight: f64,
    evidence: i64,
    weak: bool,
    recurring: bool,
    first: String,
    last: String,
}
struct Network<'a> {
    users: &'a ProfileStatistics,
    nodes: HashMap<String, usize>,
    ids: Vec<String>,
    links: Vec<Link>,
    positions: HashMap<(usize, usize), usize>,
    ratings: HashMap<String, (f64, i64)>,
}
struct Member {
    id: String,
    stamp: String,
    instant: Option<OffsetDateTime>,
}
fn or<'a>(s: &'a str, fallback: &'a str) -> &'a str {
    if s.is_empty() { fallback } else { s }
}
impl Network<'_> {
    fn user(&mut self, id: &str) -> Option<usize> {
        if id.is_empty() || !self.users.names.contains_key(id) {
            return None;
        }
        if let Some(&i) = self.nodes.get(id) {
            return Some(i);
        }
        let i = self.ids.len();
        self.ids.push(id.into());
        self.nodes.insert(id.into(), i);
        Some(i)
    }
    fn add(
        &mut self,
        a: &str,
        b: &str,
        weight: f64,
        n: i64,
        weak: bool,
        recurring: bool,
        stamp: &str,
    ) {
        if a.is_empty() || b.is_empty() || a == b {
            return;
        }
        // Keep valid nodes even when their only neighbour is outside the workspace.
        let (Some(mut left), Some(mut right)) = (self.user(a), self.user(b)) else {
            return;
        };
        if a > b {
            std::mem::swap(&mut left, &mut right)
        }
        let i = *self.positions.entry((left, right)).or_insert_with(|| {
            let i = self.links.len();
            self.links.push(Link {
                left,
                right,
                ..Link::default()
            });
            i
        });
        let link = &mut self.links[i];
        link.weight = link.weight.max(weight);
        link.evidence += n.max(1);
        link.weak |= weak;
        link.recurring |= recurring || link.evidence > 2;
        if !stamp.is_empty() {
            if link.first.is_empty() || stamp < link.first.as_str() {
                link.first = stamp.into()
            }
            if stamp > link.last.as_str() {
                link.last = stamp.into()
            }
        }
    }
    fn affinity(&mut self, row: &Document) {
        let count = |key: &str| {
            row.get_document("evidence")
                .map_or(0, |d| number(d, key, 0.) as i64)
        };
        let out = count("pairOutsideNetworkCount");
        let inside = count("pairInsideNetworkCount");
        let mutual = count("mutualSingleCount");
        let met = count("metCount");
        let n = out + inside + mutual + met + count("singleOneSidedCount");
        let w = number(row, "edgeWeight", 0.).clamp(0.05, 1.4);
        self.add(
            text(row, "leftUserId"),
            text(row, "rightUserId"),
            w,
            n,
            out > 0 || w < 0.35,
            mutual + met + inside > 1 || n > 2,
            text(row, "updatedDate"),
        )
    }
    fn rating(&mut self, from: &str, to: &str, v: f64) {
        if v <= 0. {
            return;
        }
        if let (Some(a), Some(b)) = (
            self.users.graph_genders.get(from),
            self.users.graph_genders.get(to),
        ) {
            let entry = self
                .ratings
                .entry(format!("{a}-to-{b}-avg-tenths"))
                .or_default();
            entry.0 += v;
            entry.1 += 1;
        }
    }
    fn rate(&mut self, row: &Document) {
        let a = text(row, "ownerUserId");
        let b = text(row, "relatedUserId");
        let c = text(row, "secondaryRelatedUserId");
        self.rating(a, b, number(row, "scoreGiven", 0.));
        self.rating(b, a, number(row, "scoreReceived", 0.));
        let context = text(row, "socialContext").to_lowercase();
        let mutual = row.get_bool("mutuallyRated").unwrap_or_default();
        let met = row.get_bool("met").unwrap_or_default() || context == "met";
        let base = if mutual {
            0.9
        } else if met {
            0.7
        } else if context == "inside-network" {
            0.55
        } else if context == "outside-network" {
            0.25
        } else {
            0.35
        };
        let w = (number(row, "affinityScore", 0.) / 10.).clamp(base, 1.);
        let weak = context == "outside-network" || !mutual && !met && w < 0.45;
        let recurring = mutual || met || number(row, "bridgeCount", 0.) > 1.;
        let stamp = or(text(row, "updatedDate"), text(row, "createdDate"));
        self.add(a, b, w, 1, weak, recurring, stamp);
        if !c.is_empty() {
            self.add(b, c, (w * 0.75).max(0.18), 1, weak, recurring, stamp);
            if context == "inside-network" {
                self.add(a, c, (w * 0.45).max(0.16), 1, true, false, stamp)
            }
        }
        let bridge = text(row, "bridgeUserId");
        if !bridge.is_empty() && bridge != a && bridge != b {
            self.add(bridge, b, (w * 0.35).max(0.12), 1, true, false, stamp)
        }
    }
    async fn load(&mut self, db: &Database) -> Result<()> {
        let mut events: Vec<Vec<Member>> = vec![];
        let mut index = HashMap::<String, usize>::new();
        for (name, fields, filter) in [
            (
                "userAffinityEdges",
                "leftUserId rightUserId evidence edgeWeight updatedDate",
                doc! {},
            ),
            (
                "userRates",
                "ownerUserId relatedUserId secondaryRelatedUserId socialContext mutuallyRated met affinityScore bridgeCount bridgeUserId updatedDate createdDate scoreGiven scoreReceived",
                doc! {},
            ),
            (
                "activityMembers",
                "ownerId userId invitedByUserId actionAtIso metAtIso updatedDate status",
                doc! {"ownerType":"event"},
            ),
        ] {
            let mut projection = doc! {"_id":0};
            for f in fields.split_whitespace() {
                projection.insert(f, 1);
            }
            let mut cur = db
                .collection::<Document>(name)
                .find(filter)
                .projection(projection)
                .await?;
            while let Some(row) = cur.try_next().await? {
                match name {
                    "userAffinityEdges" => self.affinity(&row),
                    "userRates" => self.rate(&row),
                    _ => {
                        let id = text(&row, "userId");
                        let action = text(&row, "actionAtIso");
                        let met = text(&row, "metAtIso");
                        self.add(
                            text(&row, "invitedByUserId"),
                            id,
                            0.38,
                            1,
                            true,
                            false,
                            or(action, or(met, text(&row, "updatedDate"))),
                        );
                        if id.is_empty() || !text(&row, "status").eq_ignore_ascii_case("accepted") {
                            continue;
                        }
                        let i = *index
                            .entry(text(&row, "ownerId").into())
                            .or_insert_with(|| {
                                events.push(vec![]);
                                events.len() - 1
                            });
                        if events[i].len() < 60 {
                            let stamp = or(met, action);
                            events[i].push(Member {
                                id: id.into(),
                                stamp: stamp.into(),
                                instant: parse_instant(stamp),
                            });
                        }
                    }
                }
            }
        }
        for members in events {
            for (i, a) in members.iter().enumerate() {
                for b in &members[i + 1..] {
                    let stamp = if a.instant > b.instant {
                        &a.stamp
                    } else {
                        &b.stamp
                    };
                    self.add(&a.id, &b.id, 0.22, 1, true, false, stamp);
                }
            }
        }
        Ok(())
    }
}

// Preserve the first-seen order of edges and neighbours for the eight label propagation passes.
struct Adjacency {
    order: Vec<usize>,
    neighbors: Vec<Vec<(usize, f64)>>,
}
impl Network<'_> {
    fn adjacency(&self) -> Adjacency {
        let mut a = Adjacency {
            order: vec![],
            neighbors: vec![vec![]; self.ids.len()],
        };
        for e in &self.links {
            for (from, to) in [(e.left, e.right), (e.right, e.left)] {
                if a.neighbors[from].is_empty() {
                    a.order.push(from)
                }
                a.neighbors[from].push((to, e.weight));
            }
        }
        a
    }
    fn communities(&self, a: &Adjacency) -> Vec<usize> {
        let mut labels: Vec<_> = (0..self.ids.len()).collect();
        let mut scores = HashMap::<usize, f64>::new();
        for _ in 0..8 {
            let mut changed = false;
            for &id in &a.order {
                scores.clear();
                for &(n, w) in &a.neighbors[id] {
                    *scores.entry(labels[n]).or_default() += w.max(0.01);
                }
                let mut best = labels[id];
                let mut top = -1.;
                for (&label, &score) in &scores {
                    if score > top || score == top && self.ids[label] < self.ids[best] {
                        best = label;
                        top = score
                    }
                }
                if labels[id] != best {
                    labels[id] = best;
                    changed = true
                }
            }
            if !changed {
                break;
            }
        }
        labels
    }
    fn structure(&self, a: &Adjacency, labels: &[usize]) -> (Counts, i64, i64) {
        let mut bridges = Counts::new();
        let mut communities = HashSet::new();
        let mut marks = vec![0; self.ids.len()];
        let mut visited = vec![0; self.ids.len()];
        let mut total = 0.;
        let mut reach = 0.;
        let limit = a.order.len().min(250);
        for (i, &id) in a.order.iter().enumerate() {
            let neighbors = &a.neighbors[id];
            let degree = neighbors.len();
            if i >= limit && degree < 2 {
                continue;
            }
            communities.clear();
            let mut weight = 0.;
            for &(n, w) in neighbors {
                communities.insert(labels[n]);
                weight += w;
                marks[n] = i + 1;
            }
            // Count links between neighbours while marking nodes reached within two hops.
            let mut linked = 0usize;
            let mut seen = 0usize;
            visited[id] = i + 1;
            for &(n, _) in neighbors {
                if i < limit && visited[n] != i + 1 {
                    visited[n] = i + 1;
                    seen += 1;
                }
                for &(other, _) in &a.neighbors[n] {
                    if marks[other] == i + 1 {
                        linked += 1;
                    }
                    if i < limit && visited[other] != i + 1 {
                        visited[other] = i + 1;
                        seen += 1;
                    }
                }
            }
            if i < limit {
                reach += seen as f64 / (a.order.len() - 1).max(1) as f64
            }
            let clustering = linked as f64 / (degree * (degree - 1)).max(1) as f64;
            total += clustering;
            if communities.len() > 1 {
                let score = ((communities.len() - 1) * 34 + degree * 4) as f64 + weight * 10.
                    - clustering * 22.;
                bridges.insert(
                    self.users.names[&self.ids[id]].clone(),
                    (score.round() as i64).max(1),
                );
            }
        }
        if bridges.len() > 8 {
            let mut pairs: Vec<_> = bridges.into_iter().collect();
            pairs.sort_unstable_by(|(a, v), (b, w)| w.cmp(v).then_with(|| a.cmp(b)));
            bridges = pairs.into_iter().take(8).collect()
        }
        (
            bridges,
            (total / a.order.len().max(1) as f64 * 100.).round() as i64,
            (reach / limit.max(1) as f64 * 100.).round() as i64,
        )
    }

    fn activity(
        &self,
        now: OffsetDateTime,
        mut existing: HashMap<String, Counts>,
        bridges: i64,
        communities: i64,
        quality: i64,
    ) -> HashMap<String, Counts> {
        #[derive(Default)]
        struct Day {
            active: i64,
            new_count: i64,
            recurring: i64,
            weak: i64,
            weight: f64,
            key: String,
        }
        let today = now.to_offset(UtcOffset::UTC).date();
        let mut out = HashMap::with_capacity(14);
        let mut days: [Day; 14] = Default::default();
        for (i, d) in days.iter_mut().enumerate() {
            let key = (today - Duration::days(i as i64)).to_string();
            if i != 0
                && let Some(old) = existing.remove(&key)
            {
                out.insert(key, old);
                continue;
            }
            d.key = key;
        }
        for e in &self.links {
            if let Some(t) = parse_instant(&e.first) {
                let i = (today - t.to_offset(UtcOffset::UTC).date()).whole_days();
                if (0..14).contains(&i) {
                    days[i as usize].new_count += 1;
                }
            }
            if let Some(t) = parse_instant(&e.last) {
                let i = (today - t.to_offset(UtcOffset::UTC).date()).whole_days();
                if e.recurring && (0..14).contains(&i) {
                    days[i as usize].recurring += 1;
                }
                for j in (i - 30).max(0)..=i.min(13) {
                    let d = &mut days[j as usize];
                    if d.key.is_empty() {
                        continue;
                    }
                    d.active += 1;
                    d.weight += e.weight.min(1.);
                    if e.weak {
                        d.weak += 1
                    }
                }
            }
        }
        for d in days {
            if !d.key.is_empty() {
                out.insert(
                    d.key,
                    Counts::from([
                        ("activeEdges".into(), d.active),
                        ("newEdges".into(), d.new_count),
                        ("recurringEdges".into(), d.recurring),
                        ("weakTies".into(), d.weak),
                        ("bridgeUsers".into(), bridges),
                        ("communities".into(), communities),
                        (
                            "networkQuality".into(),
                            (d.weight / d.active.max(1) as f64 * 100.).round() as i64,
                        ),
                        ("clusterQuality".into(), quality),
                    ]),
                );
            }
        }
        out
    }
}
fn pct(n: i64, total: i64) -> i64 {
    ((n * 100 + total / 2) / total.max(1)).min(100)
}
fn insight(nodes: i64, reach: i64, weak: i64, clustering: i64, bridges: i64) -> String {
    if nodes < 8 {
        "stats.graph.insight.cold"
    } else if reach < 45 {
        "stats.graph.insight.fragmented"
    } else if weak < 20 {
        "stats.graph.insight.closed"
    } else if clustering > 68 {
        "stats.graph.insight.cliques"
    } else if bridges < 2.max(nodes / 18) {
        "stats.graph.insight.bridge-risk"
    } else {
        "stats.graph.insight.healthy"
    }
    .into()
}

pub async fn refresh(
    db: &Database,
    p: &ProfileStatistics,
    existing: HashMap<String, Counts>,
    now: OffsetDateTime,
    community_label: &str,
) -> Result<GraphScience> {
    let mut g = Network {
        users: p,
        nodes: HashMap::new(),
        positions: HashMap::new(),
        ids: vec![],
        links: vec![],
        ratings: HashMap::new(),
    };
    if !p.names.is_empty() {
        g.load(db).await?;
    }
    let a = g.adjacency();
    let labels = g.communities(&a);
    let mut sizes = HashMap::<usize, i64>::new();
    for &i in &a.order {
        *sizes.entry(labels[i]).or_default() += 1;
    }
    let mut counts: Vec<_> = sizes.into_values().collect();
    counts.sort_unstable();
    let largest = counts.last().copied().unwrap_or_default();
    let communities = counts
        .into_iter()
        .rev()
        .enumerate()
        .map(|(i, n)| (format!("{} {}", community_label, i + 1), n))
        .collect::<Counts>();
    let (bridges, clustering, reach) = g.structure(&a, &labels);
    let nodes = g.ids.len() as i64;
    let edges = g.links.len() as i64;
    let (mut weak_count, mut recurring_count) = (0, 0);
    let mut weight = 0.;
    for e in &g.links {
        if e.weak {
            weak_count += 1
        }
        if e.recurring {
            recurring_count += 1
        }
        weight += e.weight.min(1.);
    }
    let weak = pct(weak_count, edges);
    let recurring = pct(recurring_count, edges);
    let largest_pct = pct(largest, nodes);
    let network_quality = (weight / edges.max(1) as f64 * 100.).round() as i64;
    let cluster_balance = (100. - (clustering as f64 - 38.).abs() * 2.2).max(0.);
    let cluster_quality = if nodes > 1 {
        let largest_balance = (100. - (largest_pct - 40).max(0) as f64 * 1.7).max(0.);
        let coverage = (communities.len() as f64 * 100. / (nodes as f64 / 7.).max(1.)).min(100.);
        (cluster_balance * 0.45 + largest_balance * 0.35 + coverage * 0.20).round() as i64
    } else {
        0
    };
    let weak_health = (100. - (weak as f64 - 35.).abs() * 2.1).max(0.);
    let health = ((reach as f64 * 0.36
        + weak_health * 0.24
        + cluster_balance * 0.22
        + (recurring as f64 * 2.2).min(100.) * 0.18)
        .round() as i64)
        .clamp(20, 100);
    let label = if health >= 80 {
        "stats.graph.health.good"
    } else if health >= 60 {
        "stats.graph.health.watch"
    } else {
        "stats.graph.health.risk"
    }
    .into();
    let num_bridges = bridges.len() as i64;
    let num_communities = communities.len() as i64;
    let mut metrics = Counts::from([
        ("users".into(), nodes),
        ("edges".into(), edges),
        ("communities".into(), num_communities),
        ("bridge-users".into(), num_bridges),
        (
            "avg-degree-tenths".into(),
            (edges * 20 + nodes / 2) / nodes.max(1),
        ),
        ("reachability-2-hop".into(), reach),
        ("clustering".into(), clustering),
        ("weak-tie-ratio".into(), weak),
        ("recurring-edge-ratio".into(), recurring),
        ("network-quality".into(), network_quality),
        ("cluster-quality".into(), cluster_quality),
    ]);
    for key in [
        "female-to-male-avg-tenths",
        "male-to-female-avg-tenths",
        "female-to-female-avg-tenths",
        "male-to-male-avg-tenths",
    ] {
        let (sum, n) = g.ratings.get(key).copied().unwrap_or_default();
        metrics.insert(key.into(), (sum * 10. / n.max(1) as f64).round() as i64);
    }
    let signals = Counts::from([
        ("reachability-2-hop".into(), reach),
        ("weak-tie-ratio".into(), weak),
        ("clustering".into(), clustering),
        ("recurring-edge-ratio".into(), recurring),
        ("bridge-coverage".into(), pct(num_bridges, nodes)),
        ("largest-community".into(), largest_pct),
        ("network-quality".into(), network_quality),
        ("cluster-quality".into(), cluster_quality),
    ]);
    Ok(GraphScience {
        health,
        label,
        insight: insight(nodes, reach, weak, clustering, num_bridges),
        metrics,
        bridges,
        communities,
        signals,
        daily: g.activity(now, existing, num_bridges, num_communities, cluster_quality),
    })
}
