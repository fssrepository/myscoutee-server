use super::super::dto::rates_dtos::{
    ActivityRatePageResponse as Page, RateMenuItem as Item, RateQuery,
};
use super::user_rates::{display_ids, load_users, millis, rate_items, score};
use crate::domain::accounts::service::home_user_profile::game_card;
use mongodb::{Database, bson::Document, error::Result};
use myscoutee_base::domain::accounts::count;
use serde_json::{Value, json};

struct Projection {
    item: Item,
    at: i64,
    day: i64,
    meters: i32,
    relevance: f64,
}

fn lower(v: Option<&str>) -> String {
    v.unwrap_or_default().trim().to_ascii_lowercase()
}
fn order(q: &RateQuery) -> (String, String, bool) {
    let sort = lower(q.sort.as_deref());
    let inner = [q.secondary_filter.as_deref(), q.sort_direction.as_deref()]
        .into_iter()
        .map(lower)
        .find(|k| matches!(k.as_str(), "recent" | "past" | "relevant"))
        .unwrap_or_else(|| {
            if sort == "relevance" {
                "relevant"
            } else if sort != "distance" && lower(q.sort_direction.as_deref()) == "asc" {
                "past"
            } else {
                "recent"
            }
            .into()
        });
    let ascending = inner == "past";
    let inner = if sort == "relevance" {
        "relevant".into()
    } else {
        inner
    };
    (sort, inner, ascending)
}

fn relevance(v: &Item) -> f64 {
    let (g, r) = (score(v.score_given), score(v.score_received));
    if v.direction == "mutual" {
        if g > 0. && r > 0. {
            2. * g * r / (g + r)
        } else {
            0.
        }
    } else if g > 0. {
        g
    } else {
        5.
    }
}

fn page(q: &RateQuery, items: Vec<Item>, result: &mut Page) {
    let mode = lower(Some(&q.mode));
    let dir = lower(Some(&q.direction));
    let start = millis(
        q.range_start_iso.as_deref().unwrap_or_default().trim(),
        0,
        false,
    );
    let end = millis(
        q.range_end_iso.as_deref().unwrap_or_default().trim(),
        i64::MAX,
        true,
    );
    let mut rows = Vec::new();
    if q.cursor.as_deref().unwrap_or_default().trim().is_empty() {
        result.rate_counters = Some(Default::default());
    }
    for v in items {
        let social = matches!(
            (v.mode.as_str(), v.social_context.as_deref()),
            ("individual", Some("friends-in-common")) | ("pair", Some("separated-friends"))
        );
        if let Some(counters) = &mut result.rate_counters {
            let counts = if social {
                &mut counters.social
            } else {
                &mut counters.regular
            };
            *counts
                .entry(format!("{}-{}", v.mode, v.direction))
                .or_default() += 1;
        }
        if v.direction != dir
            || social != q.social_badge_enabled.unwrap_or(false)
            || !matches!(
                (mode.as_str(), v.mode.as_str()),
                ("single", "individual") | ("pair", "pair")
            )
        {
            continue;
        }
        let at = millis(&v.happened_at, 0, false);
        if at < start || at > end {
            continue;
        }
        rows.push(Projection {
            at,
            day: at.div_euclid(86_400_000),
            meters: v.distance_meters_exact.unwrap_or_default(),
            relevance: relevance(&v),
            item: v,
        });
    }
    let (sort, inner, asc) = order(q);
    rows.sort_unstable_by(|a, b| {
        let group = if sort == "distance" {
            (a.meters / 5000).cmp(&(b.meters / 5000))
        } else if asc {
            a.day.cmp(&b.day)
        } else {
            b.day.cmp(&a.day)
        };
        let rank = b.relevance.total_cmp(&a.relevance);
        let when = b.at.cmp(&a.at);
        let within = match inner.as_str() {
            "past" => when.reverse().then(rank),
            "relevant" => rank.then(when),
            _ => when.then(rank),
        };
        let exact = if sort == "distance" {
            a.meters.cmp(&b.meters)
        } else {
            std::cmp::Ordering::Equal
        };
        group
            .then(within)
            .then(exact)
            .then_with(|| a.item.id.cmp(&b.item.id))
    });
    let cursor = q
        .cursor
        .as_ref()
        .and_then(|v| serde_json::from_str::<Value>(v).ok());
    let offset = cursor
        .as_ref()
        .and_then(|v| v["id"].as_str())
        .and_then(|id| rows.iter().position(|v| v.item.id == id.trim()))
        .map_or(0, |i| i + 1);
    let limit = q.limit.unwrap_or(50).clamp(1, 200) as usize;
    result.total = rows.len();
    result.items = rows
        .into_iter()
        .skip(offset)
        .take(limit)
        .map(|p| p.item)
        .collect();
    if offset + limit < result.total
        && let Some(last) = result.items.last()
    {
        result.next_cursor = Some(json!({"id":last.id}).to_string())
    }
}
pub async fn query_page(db: &Database, viewer: &Document, q: RateQuery) -> Result<Page> {
    let mut result = Page {
        game_counter: viewer
            .get_document("activities")
            .map(|v| count(v, "game") as i32)
            .unwrap_or_default(),
        ..Default::default()
    };
    let items = rate_items(
        db,
        viewer,
        q.campaign_id.as_deref().unwrap_or_default().trim(),
    )
    .await?;
    page(&q, items, &mut result);
    let ids = display_ids(&result.items);
    let users = load_users(db, &ids, false).await?;
    result.users = ids
        .iter()
        .filter_map(|id| users.get(id).map(game_card))
        .collect();
    Ok(result)
}
