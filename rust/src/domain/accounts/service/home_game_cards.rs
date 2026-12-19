use super::super::dto::game_dtos::{
    UserGameCardsQueryRequest, UserGameCardsQueryResponse, UserGameSocialCard as Card,
};
use super::{
    home_game_filters::matches_game_filters,
    home_game_stack::{GameStack, game_pair},
    home_user_profile::{game_card, preferences, text},
    realtime_cursor::decimal,
};
use crate::common::util::distance_util::haversine_meters;
use mongodb::{Database, bson::Document, error::Result};
use myscoutee_base::common::util::first_non_blank;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

fn affinity(user: &Document) -> f64 {
    let n = decimal(user.get("affinity"));
    if n.is_finite() { n.max(0.) } else { 0. }
}
fn distance(a: &Document, b: &Document) -> f64 {
    haversine_meters(a, b)
        .map(|m| 120000. * (1. - (m / 5000.).floor().min(12.) / 12.))
        .unwrap_or_default()
}
fn side(u: &Document, event: &str, query: &str) -> bool {
    query.is_empty()
        || [text(u, "name"), text(u, "city"), event]
            .into_iter()
            .any(|v| v.to_lowercase().contains(query))
}
fn compare(a: &(Card, f64), b: &(Card, f64)) -> Ordering {
    b.1.total_cmp(&a.1).then_with(|| a.0.id.cmp(&b.0.id))
}

pub async fn query_cards(
    db: &Database,
    viewer: &Document,
    q: UserGameCardsQueryRequest,
) -> Result<UserGameCardsQueryResponse> {
    let mut result = UserGameCardsQueryResponse::default();
    let key = |s: Option<String>| s.unwrap_or_default().trim().to_lowercase();
    let raw = key(q.mode);
    let mode = match raw.as_str() {
        m @ ("outside-network" | "separated-friends" | "friends-in-common") => m,
        _ => "single",
    };
    let s = GameStack::load(db, viewer, mode == "single").await?;
    let Some(actor) = s
        .users
        .get(&s.viewer)
        .filter(|u| text(u, "profileStatus") == "public")
    else {
        return Ok(result);
    };
    let filters = match q.filter_preferences {
        None if mode == "single" => Some(preferences(db, actor).await?),
        other => other,
    };
    let excluded = if mode == "single" {
        q.excluded_card_user_ids
    } else {
        q.excluded_social_card_ids
    }
    .unwrap_or_default();
    let skip: HashSet<_> = excluded
        .iter()
        .map(|id| id.trim())
        .filter(|id| !id.is_empty())
        .collect();
    let size = q.page_size.unwrap_or(10).clamp(1, 50) as usize;
    let offset = q
        .cursor
        .filter(|_| skip.is_empty())
        .and_then(|v| v.trim().parse::<i32>().ok())
        .unwrap_or_default()
        .max(0) as usize;
    let end = offset + size;
    let mut unseen = 0;
    let mut cards = Vec::new();
    // Bound the retained pairs by the page end while counting every matching card.
    let mut add = |card: Card, score: f64| {
        result.filter_count += 1;
        if skip.contains(card.id.as_str()) {
            return;
        }
        unseen += 1;
        cards.push((card, score));
        if cards.len() >= end * 2 {
            cards.select_nth_unstable_by(end, compare);
            cards.truncate(end);
        }
    };
    let ids: Vec<&str> = s
        .users
        .iter()
        .filter_map(|(id, u)| {
            if id == &s.viewer {
                return None;
            }
            let friend = s.neighbors[&s.viewer].contains(id);
            if mode == "separated-friends" && !friend
                || mode != "separated-friends" && (friend || text(u, "profileStatus") != "public")
            {
                return None;
            }
            matches_game_filters(u, filters.as_ref()).then_some(id.as_str())
        })
        .collect();
    let (left, right) = (key(q.left_query), key(q.right_query));
    if matches!(mode, "single" | "friends-in-common") {
        s.suggestions(mode, ids, &left, &right, &mut add)
    } else {
        s.suggest_pairs(mode, ids, &left, &right, &mut add)
    }
    cards.sort_unstable_by(compare);
    if unseen > end {
        result.next_cursor = Some(end.to_string())
    }
    let mut seen = HashSet::new();
    for (card, _) in cards.into_iter().skip(offset).take(size) {
        for id in [
            Some(&card.user_id),
            card.secondary_user_id.as_ref(),
            card.bridge_user_id.as_ref(),
        ]
        .into_iter()
        .flatten()
        {
            if seen.insert(id.clone()) {
                result.users.push(game_card(&s.users[id]));
            }
        }
        if mode == "single" {
            result.card_user_ids.push(card.user_id)
        } else {
            result.social_cards.push(card)
        }
    }
    Ok(result)
}

impl GameStack {
    fn suggestions(
        &self,
        mode: &str,
        ids: Vec<&str>,
        left: &str,
        right: &str,
        add: &mut impl FnMut(Card, f64),
    ) {
        let now = mongodb::bson::DateTime::now().timestamp_millis();
        let friends = &self.neighbors[&self.viewer];
        for id in ids {
            if self.rated.contains(id) {
                continue;
            }
            let user = &self.users[id];
            let dist = distance(&self.users[&self.viewer], user);
            let other = &self.neighbors[id];
            if mode == "single" {
                if !friends.is_disjoint(other) {
                    continue;
                }
                let mut score = self.weights.get(id).copied().unwrap_or_default() * 1_000_000.
                    + affinity(user)
                    + dist;
                if let Some(&ms) = self.latest.get(id)
                    && ms > 0
                {
                    score += 120000. / (1. + (now - ms).max(0) as f64 / 86400000. / 14.)
                }
                add(
                    Card {
                        id: id.into(),
                        user_id: id.into(),
                        ..Default::default()
                    },
                    score,
                );
                continue;
            }
            let mut count = 0;
            let Some(bridge) =
                friends
                    .intersection(other)
                    .inspect(|_| count += 1)
                    .max_by(|a, b| {
                        affinity(&self.users[*a])
                            .total_cmp(&affinity(&self.users[*b]))
                            .then_with(|| a.cmp(b))
                    })
            else {
                continue;
            };
            let event = first_non_blank([
                self.event(&self.viewer, bridge),
                self.event(id, bridge),
                "Friends in common",
            ])
            .unwrap_or_default();
            if !side(user, event, left) || !side(&self.users[bridge], event, right) {
                continue;
            }
            let score = f64::from(count) * 1_000_000.
                + affinity(&self.users[bridge])
                + dist
                + affinity(user);
            add(
                Card {
                    id: format!("{mode}:{}:{id}", self.viewer),
                    user_id: id.into(),
                    social_context: Some(mode.into()),
                    bridge_user_id: Some(bridge.clone()),
                    bridge_count: Some(count),
                    event_name: Some(event.into()),
                    ..Default::default()
                },
                score,
            );
        }
    }
    fn event(&self, a: &str, b: &str) -> &str {
        self.events
            .get(&game_pair(a, b))
            .map(String::as_str)
            .unwrap_or_default()
    }
    fn suggest_pairs(
        &self,
        mode: &str,
        mut ids: Vec<&str>,
        left: &str,
        right: &str,
        add: &mut impl FnMut(Card, f64),
    ) {
        let distances: HashMap<_, _> = ids
            .iter()
            .map(|&id| (id, distance(&self.users[&self.viewer], &self.users[id])))
            .collect();
        ids.sort_unstable_by(|a, b| {
            affinity(&self.users[*b])
                .total_cmp(&affinity(&self.users[*a]))
                .then_with(|| a.cmp(b))
        });
        for (i, &first) in ids.iter().enumerate() {
            for &second in &ids[i + 1..] {
                if self.neighbors[first].contains(second) {
                    continue;
                }
                let key = game_pair(first, second);
                if self.pairs.contains(&key) {
                    continue;
                }
                let (mut a, mut b) = (first, second);
                let separated = mode == "separated-friends";
                let event = if separated {
                    first_non_blank([
                        self.event(&self.viewer, a),
                        self.event(&self.viewer, b),
                        "Separated friends",
                    ])
                } else {
                    let wa = text(&self.users[a], "gender") == "woman";
                    let wb = text(&self.users[b], "gender") == "woman";
                    if wb && !wa || wa == wb && a > b {
                        std::mem::swap(&mut a, &mut b)
                    }
                    None
                };
                if !side(&self.users[a], event.unwrap_or_default(), left)
                    || !side(&self.users[b], event.unwrap_or_default(), right)
                {
                    continue;
                }
                let score = distance(&self.users[a], &self.users[b])
                    + (distances[a] + distances[b]) / 2. * 0.35
                    + affinity(&self.users[a])
                    + affinity(&self.users[b]);
                add(
                    Card {
                        id: format!("{mode}:{}:{key}", self.viewer),
                        user_id: a.into(),
                        secondary_user_id: Some(b.into()),
                        social_context: separated.then(|| mode.to_owned()),
                        bridge_count: separated.then_some(2),
                        event_name: event.map(str::to_owned),
                        ..Default::default()
                    },
                    score,
                )
            }
        }
    }
}
