use super::super::stable_group_planner::StableGroupPlanner;
use myscoutee_base::common::distinct_ids;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use uuid::Uuid;

#[derive(Default)]
pub struct MingleRequest {
    pub graph: StableGroupPlanner,
    pub members: Vec<String>,
    pub group_size: usize,
    pub round: usize,
    pub table_numbers: Vec<i32>,
    pub previous: Vec<Vec<String>>,
    pub genders: HashMap<String, String>,
    pub balance: bool,
    pub random: bool,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MingleTable {
    pub table_number: i32,
    pub member_user_ids: Vec<String>,
}

fn rotate_selection(mut ids: Vec<String>, count: usize, round: usize) -> Vec<String> {
    if count > 0 && count < ids.len() {
        let start = (round - 1) * count % ids.len();
        ids.rotate_left(start);
    }
    ids.truncate(count);
    ids
}

type Quotas = Vec<HashMap<String, usize>>;

// Java allocates the extra seat in an odd-sized table to the first available category.
fn balanced_members(
    ids: Vec<String>,
    genders: &HashMap<String, String>,
    size: usize,
    round: usize,
    limit: usize,
) -> (Vec<String>, Quotas) {
    let mut buckets = BTreeMap::<String, Vec<String>>::new();
    for id in ids {
        if let Some(g) = genders.get(&id).filter(|g| !g.is_empty()) {
            buckets.entry(g.clone()).or_default().push(id);
        }
    }
    if buckets.len() != 2 {
        return (vec![], vec![]);
    }
    let mut kinds: Vec<_> = buckets.into_iter().collect();
    kinds.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
    let (second, b) = kinds.pop().unwrap();
    let (first, a) = kinds.pop().unwrap();
    let half = size / 2;
    let tables = ((a.len() + b.len()) / size)
        .min(a.len() / half)
        .min(b.len() / half)
        .min(limit);
    let seats = tables * half;
    let extra = (tables * (size % 2)).min(a.len() - seats);
    let mut selected = rotate_selection(a, seats + extra, round);
    selected.extend(rotate_selection(b, tables * size - seats - extra, round));
    selected.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    let quotas = (0..tables)
        .map(|i| {
            let n = half + usize::from(i < extra);
            HashMap::from([(first.clone(), n), (second.clone(), size - n)])
        })
        .collect();
    (selected, quotas)
}

impl MingleRequest {
    pub fn generate(self) -> Vec<MingleTable> {
        let mut members = distinct_ids(self.members.iter().map(String::as_str));
        members.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
        let size = self.group_size.clamp(2, 20);
        let round = self.round.max(1);
        let mut numbers = Vec::new();
        for &n in &self.table_numbers {
            if n > 0 && !numbers.contains(&n) {
                numbers.push(n);
            }
        }
        let genders: HashMap<_, _> = self
            .genders
            .into_iter()
            .map(|(id, g)| (id.trim().to_owned(), g.trim().to_lowercase()))
            .collect();
        let mut quotas = vec![];
        if self.balance {
            let limit = if self.table_numbers.is_empty() {
                members.len()
            } else {
                numbers.len()
            };
            (members, quotas) = balanced_members(members, &genders, size, round, limit);
        }
        let count = members.len().div_ceil(size);
        if numbers.is_empty() {
            numbers.extend(1..=count as i32);
        } else {
            numbers.truncate(count);
        }
        if !self.balance && members.len() > numbers.len() * size {
            members = rotate_selection(members, size * numbers.len(), round);
            members.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
        }
        let mut tables: Vec<_> = numbers
            .into_iter()
            .map(|n| MingleTable {
                table_number: n,
                member_user_ids: vec![],
            })
            .collect();
        let mut repeats = HashMap::<String, HashMap<String, usize>>::new();
        let mut total = HashMap::<String, usize>::new();
        for history in &self.previous {
            let ids = distinct_ids(history.iter().map(String::as_str));
            for left in &ids {
                for right in &ids {
                    if left != right {
                        *repeats
                            .entry(left.clone())
                            .or_default()
                            .entry(right.clone())
                            .or_default() += 1;
                        *total.entry(left.clone()).or_default() += 1;
                    }
                }
            }
        }
        if self.random {
            members.sort_by_cached_key(|_| Uuid::new_v4());
        }
        members.sort_by_key(|uid| {
            std::cmp::Reverse(total.get(uid.as_str()).copied().unwrap_or_default())
        });
        for uid in members {
            let best = tables
                .iter()
                .enumerate()
                .filter_map(|(i, table)| {
                    let ids = &table.member_user_ids;
                    if ids.len() >= size {
                        return None;
                    }
                    let mut gap = 0;
                    if self.balance {
                        let gender = genders.get(&uid)?;
                        let same = ids
                            .iter()
                            .filter(|id| genders.get(*id) == Some(gender))
                            .count();
                        if same >= *quotas[i].get(gender)? {
                            return None;
                        }
                        gap = (same + 1).abs_diff(ids.len() - same);
                    }
                    let cost: usize = ids
                        .iter()
                        .map(|id| {
                            repeats
                                .get(&uid)
                                .and_then(|v| v.get(id))
                                .copied()
                                .unwrap_or_default()
                        })
                        .sum();
                    let weight = if self.random {
                        0.0
                    } else {
                        self.graph.group_weight(&uid, ids)
                    };
                    Some((cost, gap, weight, ids.len(), i))
                })
                .min_by(|a, b| {
                    a.0.cmp(&b.0)
                        .then(a.1.cmp(&b.1))
                        .then(b.2.total_cmp(&a.2))
                        .then(a.3.cmp(&b.3))
                        .then(a.4.cmp(&b.4))
                });
            let Some((_, _, _, _, i)) = best else {
                return Vec::new();
            };
            tables[i].member_user_ids.push(uid);
        }
        if let Some(single) = tables.iter().position(|t| t.member_user_ids.len() == 1)
            && let Some((donor, _)) = tables
                .iter()
                .enumerate()
                .filter(|(_, t)| t.member_user_ids.len() > 2)
                .max_by_key(|(i, t)| (t.member_user_ids.len(), std::cmp::Reverse(*i)))
            && let Some(id) = tables[donor].member_user_ids.pop()
        {
            tables[single].member_user_ids.push(id);
        }
        tables.retain(|t| !t.member_user_ids.is_empty());
        for t in &mut tables {
            t.member_user_ids
                .sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
        }
        tables
    }
}
