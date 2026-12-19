use crate::domain::events::dto::event_leaderboard_dtos::{
    EventLeaderboardFifaStandingRow as Fifa, EventLeaderboardGroup, EventLeaderboardMember,
    EventLeaderboardScoreStandingRow as Score,
};
use std::{cmp::Ordering, collections::HashMap};

pub fn placeholder(group: &str, id: &str) -> bool {
    id.strip_prefix(group)
        .and_then(|v| v.strip_prefix("-member-"))
        .is_some_and(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()))
}

impl Fifa {
    pub fn record_match(&mut self, scored: i32, conceded: i32) {
        self.played += 1;
        self.goals_for = self.goals_for.wrapping_add(scored);
        self.goals_against = self.goals_against.wrapping_add(conceded);
        self.goal_diff = self.goals_for.wrapping_sub(self.goals_against);
        match scored.cmp(&conceded) {
            Ordering::Greater => {
                self.wins += 1;
                self.points += 3;
            }
            Ordering::Equal => {
                self.draws += 1;
                self.points += 1;
            }
            Ordering::Less => self.losses += 1,
        }
    }
    pub fn compare(&self, b: &Self) -> Ordering {
        b.points
            .cmp(&self.points)
            .then_with(|| b.goal_diff.cmp(&self.goal_diff))
            .then_with(|| b.goals_for.cmp(&self.goals_for))
            .then_with(|| {
                self.member_name
                    .encode_utf16()
                    .cmp(b.member_name.encode_utf16())
            })
    }
}
impl Score {
    pub fn compare(&self, b: &Self) -> Ordering {
        b.total.cmp(&self.total).then_with(|| {
            self.member_name
                .encode_utf16()
                .cmp(b.member_name.encode_utf16())
        })
    }
}

// Rank only assigned players and open seats. Former players are added for display later.
pub fn generate(group: &mut EventLeaderboardGroup, members: &[EventLeaderboardMember], mode: &str) {
    group.score_rows.clear();
    group.fifa_rows.clear();
    group.advancing_member_ids.clear();
    let mut advance = |id: &str| {
        if group.advancing_member_ids.len() < (group.advance_per_group.max(0) as usize)
            && !id.trim().is_empty()
            && (group.group_id.is_empty() || !placeholder(&group.group_id, id))
        {
            group.advancing_member_ids.push(id.into());
        }
    };
    if mode.eq_ignore_ascii_case("Fifa") {
        let mut rows: HashMap<_, _> = members
            .iter()
            .map(|m| {
                (
                    m.member_id.as_str(),
                    Fifa {
                        member_id: m.member_id.clone(),
                        member_name: m.member_name.clone(),
                        ..Default::default()
                    },
                )
            })
            .collect();
        for m in &group.fifa_matches {
            let (home, away) = (m.home_member_id.as_str(), m.away_member_id.as_str());
            if !rows.contains_key(home) || !rows.contains_key(away) {
                continue;
            }
            if home != away
                && let Some(row) = rows.get_mut(home)
            {
                row.record_match(m.home_score, m.away_score);
            }
            if let Some(row) = rows.get_mut(away) {
                row.record_match(m.away_score, m.home_score);
            }
        }
        group.fifa_rows = rows.into_values().collect();
        group.fifa_rows.sort_by(|a, b| {
            a.compare(b)
                .then_with(|| a.member_id.encode_utf16().cmp(b.member_id.encode_utf16()))
        });
        for r in &group.fifa_rows {
            advance(&r.member_id);
        }
    } else {
        let mut rows: HashMap<_, _> = members
            .iter()
            .map(|m| {
                (
                    m.member_id.as_str(),
                    Score {
                        member_id: m.member_id.clone(),
                        member_name: m.member_name.clone(),
                        ..Default::default()
                    },
                )
            })
            .collect();
        for e in &group.score_entries {
            if let Some(row) = rows.get_mut(e.member_id.as_str()) {
                row.total = row.total.wrapping_add(e.value);
                row.updates += 1;
            }
        }
        group.score_rows = rows.into_values().collect();
        group.score_rows.sort_by(|a, b| {
            a.compare(b)
                .then_with(|| a.member_id.encode_utf16().cmp(b.member_id.encode_utf16()))
        });
        for r in &group.score_rows {
            advance(&r.member_id);
        }
    }
}
