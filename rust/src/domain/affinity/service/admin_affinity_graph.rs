use super::super::dto::admin_affinity_graph::*;
use super::absolute_affinity::{number, text};
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
    error::Result,
};
use myscoutee_base::common::{iso, trimmed_strings};
use serde::Deserialize;
use serde_json::{Value, json};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use time::OffsetDateTime;

pub(super) const MAX_ZOOM: i32 = 6;
pub(super) const NODE_BUDGET: i32 = 1000;
pub(super) const EDGE_BUDGET: i32 = 5000;
pub(super) const WORLD_RADIUS: f64 = 620.;
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GraphQuery {
    pub admin_user_id: String,
    pub min_weight: Option<f64>,
    pub max_weight: Option<f64>,
    pub depth: i32,
    pub forest_level: i32,
    pub limit: Option<i32>,
    pub offset: i32,
    pub z: i32,
    pub x: i32,
    pub y: i32,
    pub layout_version: String,
    pub component_id: String,
    #[serde(skip)]
    pub user_id: String,
}
impl GraphQuery {
    pub(super) fn weight_range(&self) -> (f64, f64) {
        let lo = self
            .min_weight
            .filter(|n| n.is_finite())
            .unwrap_or(0.)
            .clamp(0., 1.);
        let hi = self
            .max_weight
            .filter(|n| n.is_finite())
            .unwrap_or(1.)
            .clamp(0., 1.);
        (lo.min(hi), lo.max(hi))
    }
    pub(super) fn tile(&self, zoom: i32) -> (i32, i32, i32) {
        let z = self.z.clamp(0, zoom.clamp(0, 30));
        let last = (1 << z) - 1;
        (z, self.x.clamp(0, last), self.y.clamp(0, last))
    }
    pub(super) fn page(&self, total: i32, m: &GraphMeta) -> GraphForests {
        let mut levels = 0;
        while (16i64 << levels) < i64::from(total) {
            levels += 1
        }
        let level = self.forest_level.clamp(0, levels);
        let limit = self
            .limit
            .unwrap_or((16i64 << level).min(i32::MAX as i64) as i32)
            .min(total)
            .max(1);
        GraphForests {
            generated_at_iso: m.generated_at_iso.clone(),
            source: m.source.clone(),
            layout_version: m.layout_version.clone(),
            forest_count: total,
            forest_level: level,
            max_forest_level: levels,
            limit,
            offset: self.offset.clamp(0, total),
            forests: vec![],
        }
    }
}
pub(super) fn scope(group: Option<&str>) -> &str {
    group.unwrap_or("dating")
}
pub(super) fn initials(s: &str) -> String {
    s.split_whitespace()
        .filter_map(|w| w.chars().next())
        .take(3)
        .collect::<String>()
        .to_uppercase()
}
fn node_order(a: &GraphNode, b: &GraphNode) -> Ordering {
    a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id))
}
fn edge_order(a: &GraphEdge, b: &GraphEdge) -> Ordering {
    a.source
        .cmp(&b.source)
        .then_with(|| a.target.cmp(&b.target))
}
pub(super) struct Snapshot {
    pub meta: GraphMeta,
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
    pub by_id: HashMap<String, usize>,
}
pub(super) fn edge_id(row: &Document, a: &str, b: &str) -> String {
    match row.get("_id") {
        Some(Bson::ObjectId(id)) => id.to_hex(),
        Some(Bson::String(s)) if !s.trim().is_empty() => s.trim().into(),
        _ => format!("{}:{}", a.min(b), a.max(b)),
    }
}
pub(super) async fn load(
    db: &Database,
    group: Option<&str>,
    q: &GraphQuery,
    materialized: bool,
) -> Result<Snapshot> {
    let now = OffsetDateTime::now_utc();
    let stamp = iso(now);
    let scope = scope(group);
    let version = if materialized {
        format!("layout-{}-{}", scope, now.unix_timestamp_nanos() / 1000000)
    } else {
        format!("live-{scope}-{stamp}")
    };
    let meta = GraphMeta {
        generated_at_iso: stamp,
        source: if materialized { "materialized" } else { "http" }.into(),
        layout_version: version,
        max_zoom: MAX_ZOOM,
        tile_size: 256,
        node_render_budget: NODE_BUDGET,
        edge_render_budget: EDGE_BUDGET,
        materialized,
        ..Default::default()
    };
    let mut g = Snapshot {
        meta,
        nodes: vec![],
        edges: vec![],
        by_id: HashMap::new(),
    };
    let mut cur=db.collection::<GraphNode>("users").find(doc!{"workspaceGroupId":group}).projection(doc!{"_id":0,"userId":1,"name":1,"initials":1,"gender":1,"city":1,"age":1,"headline":1,"traitLabel":1,"statusText":1,"profileStatus":1,"images":1}).await?;
    while let Some(mut node) = cur.try_next().await? {
        node.id = node.id.trim().to_owned();
        if node.id.is_empty() || node.id.starts_with("admin-demo-") {
            continue;
        }
        node.profile_status = node.profile_status.trim().into();
        if !matches!(
            node.profile_status.to_lowercase().as_str(),
            "public" | "friends only" | "host only"
        ) {
            continue;
        }
        let name: String = [node.name.trim(), node.initials.trim(), &node.id]
            .into_iter()
            .find(|v| !v.is_empty())
            .unwrap_or_default()
            .into();
        node.name = name;
        node.initials = if node.initials.trim().is_empty() {
            initials(&node.name)
        } else {
            node.initials
                .trim()
                .chars()
                .take(3)
                .collect::<String>()
                .to_uppercase()
        };
        node.gender = node.gender.trim().into();
        node.city = node.city.trim().into();
        node.headline = node.headline.trim().into();
        node.trait_label = node.trait_label.trim().into();
        node.status_text = node.status_text.trim().into();
        node.images = trimmed_strings(node.images.iter().map(String::as_str));
        node.image = node.images.first().cloned();
        if let Some(&i) = g.by_id.get(&node.id) {
            g.nodes[i] = node
        } else {
            g.by_id.insert(node.id.clone(), g.nodes.len());
            g.nodes.push(node);
        }
    }
    g.meta.member_count = g.nodes.len() as i32;
    if g.nodes.len() < 2 {
        return Ok(g);
    }
    let mut edges = db
        .collection::<Document>("userAffinityEdges")
        .find(doc! {})
        .projection(
            doc! {"leftUserId":1,"rightUserId":1,"edgeWeight":1,"affinityScore":1,"updatedDate":1},
        )
        .await?;
    let mut pairs = HashMap::<(String, String), GraphEdge>::new();
    while let Some(row) = edges.try_next().await? {
        let a = text(&row, "leftUserId");
        let b = text(&row, "rightUserId");
        if a == b || !g.by_id.contains_key(a) || !g.by_id.contains_key(b) {
            continue;
        }
        let weight = number(&row, "edgeWeight", number(&row, "affinityScore", 0.)).clamp(0., 1.);
        if weight <= 0. {
            continue;
        }
        let pair = (a.min(b).to_owned(), a.max(b).to_owned());
        if pairs.get(&pair).is_some_and(|e| e.weight >= weight) {
            continue;
        }
        pairs.insert(
            pair,
            GraphEdge {
                id: edge_id(&row, a, b),
                source: a.into(),
                target: b.into(),
                weight,
                affinity_score: number(&row, "affinityScore", weight),
                updated_date: text(&row, "updatedDate").into(),
            },
        );
    }
    let (lo, hi) = q.weight_range();
    g.edges = pairs
        .into_values()
        .filter(|e| (lo..=hi).contains(&e.weight))
        .collect();
    g.edges.sort_unstable_by(edge_order);
    g.meta.link_count = g.edges.len() as i32;
    Ok(g)
}

impl Snapshot {
    fn neighborhood(&self, q: &GraphQuery) -> GraphNeighborhood {
        let depth = q.depth.clamp(1, 3);
        let id = q.user_id.trim();
        let mut result = GraphNeighborhood {
            generated_at_iso: self.meta.generated_at_iso.clone(),
            source: self.meta.source.clone(),
            layout_version: self.meta.layout_version.clone(),
            center_user_id: id.into(),
            depth,
            ..Default::default()
        };
        let Some(&root) = self.by_id.get(id) else {
            return result;
        };
        let mut adj = vec![vec![]; self.nodes.len()];
        for e in &self.edges {
            let a = self.by_id[&e.source];
            let b = self.by_id[&e.target];
            adj[a].push(b);
            adj[b].push(a);
        }
        let mut seen = vec![false; adj.len()];
        seen[root] = true;
        let mut queue = vec![root];
        let mut start = 0;
        for _ in 0..depth {
            let end = queue.len();
            for i in start..end {
                let a = queue[i];
                for &b in &adj[a] {
                    if !seen[b] {
                        seen[b] = true;
                        queue.push(b)
                    }
                }
            }
            start = end;
        }
        result.nodes = queue.into_iter().map(|i| self.nodes[i].clone()).collect();
        result.nodes.sort_unstable_by(node_order);
        result.edges = self
            .edges
            .iter()
            .filter(|e| seen[self.by_id[&e.source]] && seen[self.by_id[&e.target]])
            .cloned()
            .collect();
        result
    }
}
pub(super) fn round(v: f64) -> f64 {
    (v * 1000. + 0.5).floor() / 1000.
}
#[derive(Default, Clone, Copy)]
pub(super) struct Position {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}
pub(super) fn center(i: usize) -> Position {
    let angle = i as f64 * 2.399963229728653;
    let d = if i == 0 {
        0.
    } else {
        70. + (i as f64).sqrt() * 42.
    };
    Position {
        x: angle.cos() * d,
        y: ((i % 3) as f64 - 1.) * 10.,
        z: angle.sin() * d,
    }
}
impl Position {
    pub fn point(self, id: &str, i: usize, n: usize) -> Self {
        if n <= 1 {
            return self;
        }
        let hash = id.encode_utf16().fold(2166136261u32, |h, c| {
            (h ^ u32::from(c)).wrapping_mul(16777619)
        });
        let r = ((n as f64).sqrt() * 4.6).max(7.);
        let y = 1. - i as f64 / (n - 1) as f64 * 2.;
        let shell = (1. - y * y).max(0.).sqrt();
        let theta = std::f64::consts::PI * (3. - 5f64.sqrt()) * i as f64
            + (hash % 1000) as f64 / 1000. * 0.45;
        Self {
            x: self.x + theta.cos() * shell * r,
            y: self.y + y * r,
            z: self.z + theta.sin() * shell * r,
        }
    }
    pub fn tile(self, z: i32) -> (i32, i32) {
        let axis = |v: f64| {
            (((v + WORLD_RADIUS) / (WORLD_RADIUS * 2.)).clamp(0., 0.999999) * f64::from(1 << z))
                as i32
        };
        (axis(self.x), axis(self.z))
    }
}
pub(super) struct Component {
    pub nodes: Vec<usize>,
    representative: usize,
    links: i32,
    weight: f64,
}
pub(super) struct Layout {
    pub parts: Vec<Component>,
    degrees: Vec<i32>,
    weighted: Vec<f64>,
    highest: f64,
}
pub(super) fn component_id(i: usize) -> String {
    format!("c{i}")
}
fn root(parent: &mut [usize], mut i: usize) -> usize {
    while parent[i] != i {
        parent[i] = parent[parent[i]];
        i = parent[i]
    }
    i
}
impl Snapshot {
    pub(super) fn components(&mut self) -> Layout {
        let n = self.nodes.len();
        let mut l = Layout {
            parts: vec![],
            degrees: vec![0; n],
            weighted: vec![0.; n],
            highest: 0.,
        };
        let mut parent: Vec<usize> = (0..n).collect();
        for e in &self.edges {
            let a = self.by_id[&e.source];
            let b = self.by_id[&e.target];
            let left = root(&mut parent, a);
            let right = root(&mut parent, b);
            parent[right] = left;
            for i in [a, b] {
                l.degrees[i] += 1;
                l.weighted[i] += e.weight;
                l.highest = l.highest.max(l.weighted[i]);
            }
        }
        let mut index = HashMap::new();
        for i in 0..n {
            let id = root(&mut parent, i);
            let j = *index.entry(id).or_insert_with(|| {
                let j = l.parts.len();
                l.parts.push(Component {
                    nodes: vec![],
                    representative: i,
                    links: 0,
                    weight: 0.,
                });
                j
            });
            let part = &mut l.parts[j];
            part.nodes.push(i);
            let k = part.representative;
            if l.degrees[i] > l.degrees[k]
                || l.degrees[i] == l.degrees[k]
                    && (l.weighted[i] > l.weighted[k]
                        || l.weighted[i] == l.weighted[k]
                            && node_order(&self.nodes[i], &self.nodes[k]).is_lt())
            {
                part.representative = i
            }
        }
        for e in &self.edges {
            let part = &mut l.parts[index[&root(&mut parent, self.by_id[&e.source])]];
            part.links += 1;
            part.weight += e.weight;
        }
        l.parts.sort_unstable_by(|a, b| {
            b.nodes
                .len()
                .cmp(&a.nodes.len())
                .then_with(|| self.nodes[a.nodes[0]].id.cmp(&self.nodes[b.nodes[0]].id))
        });
        self.meta.component_count = l.parts.len() as i32;
        self.meta.isolated_count = l
            .parts
            .iter()
            .filter(|p| p.nodes.len() == 1 && p.links == 0)
            .count() as i32;
        l
    }
    pub(super) fn forest(&self, i: usize, c: &Component) -> GraphForest {
        let n = &self.nodes[c.representative];
        let p = center(i);
        GraphForest {
            component_id: component_id(i),
            representative_user_id: n.id.clone(),
            representative_name: n.name.clone(),
            representative_initials: n.initials.clone(),
            gender: n.gender.clone(),
            member_count: c.nodes.len() as i32,
            edge_count: c.links,
            weighted_degree: round(c.weight),
            x: round(p.x),
            y: round(p.y),
            z: round(p.z),
            radius: round(((c.nodes.len() as f64).sqrt() * 5.5).max(3.)),
        }
    }
    pub(super) fn positioned(&self, l: &Layout, i: usize, part: &str, p: Position) -> GraphNode {
        let centrality = if l.highest > 0. {
            round(l.weighted[i] / l.highest)
        } else {
            0.
        };
        GraphNode {
            component_id: Some(part.into()),
            x: Some(round(p.x)),
            y: Some(round(p.y)),
            z: Some(round(p.z)),
            degree: Some(l.degrees[i]),
            weighted_degree: Some(round(l.weighted[i])),
            centrality: Some(centrality),
            ..self.nodes[i].clone()
        }
    }
    fn tile(&self, q: &GraphQuery, l: &Layout) -> GraphTile {
        let (z, x, y) = q.tile(MAX_ZOOM);
        let mut out = GraphTile {
            generated_at_iso: self.meta.generated_at_iso.clone(),
            source: "http".into(),
            layout_version: if q.layout_version.trim().is_empty() {
                self.meta.layout_version.clone()
            } else {
                q.layout_version.trim().into()
            },
            z,
            x,
            y,
            ..Default::default()
        };
        let mut visible = HashSet::new();
        for (i, c) in l.parts.iter().enumerate() {
            let part = component_id(i);
            if !q.component_id.trim().is_empty() && q.component_id.trim() != part {
                continue;
            }
            let origin = center(i);
            for (j, &id) in c.nodes.iter().enumerate() {
                let n = &self.nodes[id];
                let p = origin.point(&n.id, j, c.nodes.len());
                if p.tile(z) != (x, y) {
                    continue;
                }
                out.node_count += 1;
                if out.node_count <= NODE_BUDGET {
                    out.nodes.push(self.positioned(l, id, &part, p));
                    visible.insert(n.id.as_str());
                } else {
                    out.truncated = true
                }
            }
        }
        for e in &self.edges {
            if !visible.contains(e.source.as_str()) || !visible.contains(e.target.as_str()) {
                continue;
            }
            if out.edges.len() == EDGE_BUDGET as usize {
                out.truncated = true;
                break;
            }
            out.edges.push(e.clone());
        }
        out.edge_count = out.edges.len() as i32;
        out
    }
}
pub async fn live(db: &Database, group: Option<&str>, view: &str, q: &GraphQuery) -> Result<Value> {
    let mut g = load(db, group, q, false).await?;
    if view == "full" {
        g.nodes.sort_unstable_by(node_order);
        return Ok(json!(Graph {
            generated_at_iso: g.meta.generated_at_iso,
            source: g.meta.source,
            layout_version: g.meta.layout_version,
            nodes: g.nodes,
            edges: g.edges
        }));
    }
    if view == "neighborhood" {
        return Ok(json!(g.neighborhood(q)));
    }
    let layout = g.components();
    match view {
        "tiles" => Ok(json!(g.tile(q, &layout))),
        "forests" => {
            let mut page = q.page(layout.parts.len() as i32, &g.meta);
            page.forests = layout
                .parts
                .iter()
                .enumerate()
                .skip(page.offset as usize)
                .take(page.limit as usize)
                .map(|(i, c)| g.forest(i, c))
                .collect();
            Ok(json!(page))
        }
        _ => Ok(json!(g.meta)),
    }
}
