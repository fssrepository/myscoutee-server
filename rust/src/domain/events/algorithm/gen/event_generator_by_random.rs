use super::super::stable_group_planner::{GroupRange, StableGroupPlanner};
use std::collections::{HashMap, HashSet};

#[derive(Clone)]
pub struct GroupTarget {
    pub group_id: String,
    pub owner_id: String,
    pub range: GroupRange,
    pub locked: Vec<String>,
    pub ordinal: usize,
}

pub struct GroupPlan {
    pub target: GroupTarget,
    pub members: Vec<String>,
}

fn fallback_groups(mut users: Vec<String>, ranges: &[GroupRange]) -> Vec<Vec<String>> {
    users.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    let (mut minimum, mut maximum, mut n) = (0, 0, 0);
    for r in ranges {
        if minimum + r.min > users.len() {
            break;
        }
        minimum += r.min;
        maximum += r.max;
        n += 1;
    }
    users.truncate(maximum);
    let mut remaining = users.into_iter();
    let mut result = Vec::new();
    for r in &ranges[..n] {
        minimum -= r.min;
        let size = r
            .max
            .min(r.min.max(remaining.len().saturating_sub(minimum)));
        if size > remaining.len() {
            break;
        }
        result.push(remaining.by_ref().take(size).collect());
    }
    result
}

// Preserve existing assignments and validate tournament coverage before any writes.
pub fn generate_targets(
    p: &StableGroupPlanner,
    users: &[String],
    mut targets: Vec<GroupTarget>,
    kinds: &HashMap<String, String>,
    exact: bool,
) -> Option<Vec<GroupPlan>> {
    let available: HashSet<_> = p.users().collect();
    let mut pool = HashSet::new();
    let mut remaining: Vec<_> = users
        .iter()
        .filter(|id| available.contains(id.as_str()) && pool.insert((*id).clone()))
        .cloned()
        .collect();
    if targets.is_empty() || pool.is_empty() && !exact {
        return Some(vec![]);
    }
    let mut anchored = HashSet::new();
    for target in &mut targets {
        target
            .locked
            .retain(|id| pool.contains(id) && anchored.insert(id.clone()));
    }
    remaining.retain(|id| !anchored.contains(id));
    let mut plans = Vec::new();
    let mut empty = Vec::new();
    for t in &targets {
        let count = t.locked.len();
        if count > t.range.max {
            continue;
        }
        if count == 0 {
            empty.push(t.clone());
            continue;
        }
        let (lower, upper) = (t.range.min.saturating_sub(count), t.range.max - count);
        let mut fill = if upper > 0 {
            p.plan_invite_batch(&remaining, &t.locked, upper)
        } else {
            vec![]
        };
        if fill.len() < lower && exact {
            fill = remaining.clone();
            fill.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
            fill.truncate(upper);
        }
        if fill.len() < lower {
            continue;
        }
        let used: HashSet<_> = fill.iter().collect();
        remaining.retain(|id| !used.contains(id));
        let mut members = t.locked.clone();
        members.extend(fill);
        plans.push(GroupPlan {
            target: t.clone(),
            members,
        });
    }
    if !empty.is_empty() {
        let ranges: Vec<_> = empty.iter().map(|t| t.range).collect();
        let mut groups = p.plan_groups(&remaining, &ranges, kinds);
        if exact && groups.len() != empty.len() {
            groups = fallback_groups(remaining, &ranges);
        }
        for (target, members) in empty.into_iter().zip(groups) {
            plans.push(GroupPlan { target, members });
        }
    }
    if !exact {
        return Some(plans);
    }
    let mut assigned: HashMap<_, _> = plans
        .into_iter()
        .map(|p| (p.target.group_id, p.members))
        .collect();
    let mut result = Vec::new();
    let mut seen = HashSet::new();
    for target in targets {
        let members = assigned.remove(&target.group_id).unwrap_or_default();
        if !seen.insert(target.group_id.clone())
            || !members.is_empty()
                && !(target.range.min..=target.range.max).contains(&members.len())
        {
            return None;
        }
        for id in &members {
            if !pool.remove(id) {
                return None;
            }
        }
        result.push(GroupPlan { target, members });
    }
    pool.is_empty().then_some(result)
}
