use crate::domain::affinity::api::campaign_graphs::GraphSnapshot;
use std::collections::{BTreeMap, HashMap};

// Keep the strongest observation for each undirected pair.
#[derive(Default)]
pub struct StableGroupPlanner {
    weights: HashMap<String, HashMap<String, f64>>,
}

#[derive(Default)]
struct InviteScore {
    anchor: f64,
    selected: f64,
    degree: f64,
}

impl StableGroupPlanner {
    pub fn new(snapshot: GraphSnapshot) -> Self {
        let mut result = Self::default();
        let weights = &mut result.weights;
        for id in snapshot.users {
            weights.entry(id).or_default();
        }
        for edge in snapshot.edges {
            let (a, b) = (edge.left, edge.right);
            if a == b || a.is_empty() || b.is_empty() || edge.weight <= 0.0 {
                continue;
            }
            let w = weights
                .entry(a.clone())
                .or_default()
                .entry(b.clone())
                .or_default();
            *w = w.max(edge.weight);
            let w = *w;
            weights.entry(b).or_default().insert(a, w);
        }
        result
    }

    pub fn users(&self) -> impl Iterator<Item = &str> {
        self.weights.keys().map(String::as_str)
    }

    // The priority job allows partial batches and has no type quotas.
    pub fn plan_invite_batch(
        &self,
        candidates: &[String],
        locked: &[String],
        limit: usize,
    ) -> Vec<String> {
        let anchors: HashMap<_, _> = locked
            .iter()
            .enumerate()
            .filter(|(_, id)| self.weights.contains_key(*id))
            .map(|(i, id)| (id.as_str(), i))
            .collect();
        let pool: HashMap<_, _> = candidates
            .iter()
            .enumerate()
            .filter(|(_, id)| self.weights.contains_key(*id) && !anchors.contains_key(id.as_str()))
            .map(|(i, id)| (id.as_str(), i))
            .collect();
        let mut scores = HashMap::new();
        for &id in pool.keys() {
            let mut anchor = BTreeMap::new();
            let mut degree = BTreeMap::new();
            // Keep the addition order stable even when the map seed changes.
            for (other, &w) in &self.weights[id] {
                if let Some(i) = anchors.get(other.as_str()) {
                    anchor.insert(i, w);
                }
                if let Some(i) = pool.get(other.as_str()) {
                    degree.insert(i, w);
                }
            }
            scores.insert(
                id,
                InviteScore {
                    anchor: anchor.values().sum(),
                    degree: degree.values().sum(),
                    selected: 0.0,
                },
            );
        }
        let mut result = Vec::new();
        while result.len() < limit && !scores.is_empty() {
            let mut best = "";
            let mut highest = 0.0;
            for (&id, s) in &scores {
                if result.is_empty() && anchors.is_empty() {
                    if s.degree <= 0.0 {
                        continue;
                    }
                } else if s.anchor <= 0.0 && s.selected <= 0.0 {
                    continue;
                }
                let score = s.anchor * 100.0 + s.selected * 10.0 + s.degree;
                if best.is_empty()
                    || score > highest
                    || score == highest && id.encode_utf16().cmp(best.encode_utf16()).is_lt()
                {
                    best = id;
                    highest = score
                }
            }
            if best.is_empty() {
                break;
            }
            result.push(best.to_owned());
            scores.remove(best);
            for (other, &w) in &self.weights[best] {
                if let Some(row) = scores.get_mut(other.as_str()) {
                    row.selected += w;
                }
            }
        }
        result
    }
}

use std::collections::HashSet;
#[derive(Clone, Copy)]
pub struct GroupRange {
    pub min: usize,
    pub max: usize,
}
struct Component {
    ids: Vec<String>,
    weight: f64,
}

impl StableGroupPlanner {
    fn components(&self, pool: &[String]) -> Vec<Component> {
        let mut available: HashSet<_> = pool.iter().map(String::as_str).collect();
        let mut result = Vec::new();
        for root in pool {
            if !available.remove(root.as_str()) {
                continue;
            }
            let mut ids = vec![root.clone()];
            let mut i = 0;
            while i < ids.len() {
                let edges = &self.weights[&ids[i]];
                for other in edges.keys() {
                    if available.remove(other.as_str()) {
                        ids.push(other.clone());
                    }
                }
                i += 1;
            }
            if ids.len() < 2 {
                continue;
            }
            ids.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
            let mut inside: HashSet<_> = ids.iter().map(String::as_str).collect();
            let mut weight = 0.0;
            for id in &ids {
                inside.remove(id.as_str());
                let mut edges: Vec<_> = self.weights[id]
                    .keys()
                    .filter(|x| inside.contains(x.as_str()))
                    .collect();
                edges.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
                for other in edges {
                    weight += self.weights[id][other];
                }
            }
            result.push(Component { ids, weight });
        }
        result.sort_by(|a, b| {
            a.ids
                .len()
                .cmp(&b.ids.len())
                .then_with(|| b.weight.total_cmp(&a.weight))
                .then_with(|| a.ids[0].encode_utf16().cmp(b.ids[0].encode_utf16()))
        });
        result
    }

    fn target_rooms(
        &self,
        pool: &[String],
        ranges: &[GroupRange],
        minimum: usize,
    ) -> Option<Vec<Vec<String>>> {
        let Some((r, tail)) = ranges.split_first() else {
            return Some(vec![]);
        };
        let lower = r.min.max(2);
        let remaining = minimum - lower;
        for c in self.components(pool) {
            let limit = r.max.min(c.ids.len()).min(pool.len() - remaining);
            if limit < lower {
                continue;
            }
            // Without type quotas a smaller room uses a prefix of this same selection.
            let selected = self.plan_invite_batch(&c.ids, &[], limit);
            for size in (lower..=selected.len()).rev() {
                let used: HashSet<_> = selected[..size].iter().collect();
                let rest: Vec<_> = pool
                    .iter()
                    .filter(|id| !used.contains(id))
                    .cloned()
                    .collect();
                if let Some(mut found) = self.target_rooms(&rest, tail, remaining) {
                    found.insert(0, selected[..size].to_vec());
                    return Some(found);
                }
            }
        }
        None
    }
    pub(crate) fn group_weight(&self, id: &str, group: &[String]) -> f64 {
        group
            .iter()
            .filter_map(|other| self.weights.get(id)?.get(other))
            .sum()
    }
    fn swap_pair(
        &self,
        left: &mut [String],
        right: &mut [String],
        kinds: &HashMap<String, String>,
    ) -> bool {
        let (mut best, mut pair) = (0.0, None);
        for (a, x) in left.iter().enumerate() {
            for (b, y) in right.iter().enumerate() {
                if kinds.get(x).map_or("", String::as_str)
                    != kinds.get(y).map_or("", String::as_str)
                {
                    continue;
                }
                let weight = self.weights[x].get(y).copied().unwrap_or_default();
                let gain_a = self.group_weight(y, left) - weight - self.group_weight(x, left);
                let gain_b = self.group_weight(x, right) - weight - self.group_weight(y, right);
                if gain_a + gain_b > best {
                    best = gain_a + gain_b;
                    pair = Some((a, b));
                }
            }
        }
        if let Some((a, b)) = pair {
            std::mem::swap(&mut left[a], &mut right[b]);
            true
        } else {
            false
        }
    }

    // Choose the longest feasible prefix before the scheduler applies its coverage rule.
    pub fn plan_groups(
        &self,
        users: &[String],
        ranges: &[GroupRange],
        kinds: &HashMap<String, String>,
    ) -> Vec<Vec<String>> {
        let mut pool: Vec<_> = users
            .iter()
            .filter(|id| self.weights.contains_key(*id))
            .cloned()
            .collect();
        pool.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
        pool.dedup();
        let mut minimum: usize = ranges.iter().map(|r| r.min.max(2)).sum();
        let mut groups = Vec::new();
        for n in (1..=ranges.len()).rev() {
            if pool.len() >= minimum
                && let Some(found) = self.target_rooms(&pool, &ranges[..n], minimum)
            {
                groups = found;
                break;
            }
            minimum -= ranges[n - 1].min.max(2);
        }
        for _ in 0..5 {
            let mut changed = false;
            for i in 0..groups.len() {
                let (left, right) = groups.split_at_mut(i + 1);
                for other in right {
                    changed |= self.swap_pair(&mut left[i], other, kinds);
                }
            }
            if !changed {
                break;
            }
        }
        for g in &mut groups {
            g.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
        }
        groups
    }
}
