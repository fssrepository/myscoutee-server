use super::{
    feedback::query_states,
    feedback_counter_work::text,
    feedback_detail::cards_by_event,
    feedback_evaluation::window,
    feedback_received::{feedback_events, received_by_event},
};
use axum::http::StatusCode;
use mongodb::{Database, bson::Document};
use myscoutee_base::{common::parse_exact_instant, domain::accounts::counters};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::cmp::Ordering;
use std::collections::HashMap;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageQuery {
    filter: Option<String>,
    page: Option<i32>,
    page_size: Option<i32>,
    campaign_id: Option<String>,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot {
    submitted_cards_by_id: HashMap<String, bool>,
    submitted_answers_by_card_id: HashMap<String, Value>,
    submitted_events_by_id: HashMap<String, String>,
    removed_events_by_id: HashMap<String, bool>,
    removed_event_dates_by_id: HashMap<String, String>,
    organizer_notes_by_event_id: HashMap<String, String>,
}

fn string<'a>(row: &'a Value, key: &str) -> &'a str {
    row[key].as_str().unwrap_or_default()
}
fn snapshot(rows: Value) -> Snapshot {
    let mut state = Snapshot::default();
    let Value::Array(rows) = rows else {
        return state;
    };
    for mut row in rows {
        let id = string(&row, "eventId").to_owned();
        if id.is_empty() {
            continue;
        }
        if row["removed"] == true {
            state.removed_events_by_id.insert(id.clone(), true);
            let date = string(&row, "removedAtIso");
            if !date.is_empty() {
                state
                    .removed_event_dates_by_id
                    .insert(id.clone(), date.to_owned());
            }
        }
        for (field, map) in [
            ("submittedAtIso", &mut state.submitted_events_by_id),
            ("organizerNote", &mut state.organizer_notes_by_event_id),
        ] {
            let value = string(&row, field);
            if !value.is_empty() {
                map.insert(id.clone(), value.to_owned());
            }
        }
        if let Value::Object(cards) = row["answersByCardId"].take() {
            for (key, answer) in cards {
                state.submitted_cards_by_id.insert(key.clone(), true);
                state.submitted_answers_by_card_id.insert(key, answer);
            }
        }
    }
    state
}

fn millis(s: &str) -> Option<i64> {
    parse_exact_instant(s).map(|t| t.unix_timestamp_nanos().div_euclid(1_000_000) as i64)
}
fn latest(rows: &[Value]) -> Option<i64> {
    rows.iter()
        .filter_map(|row| {
            millis(string(row, "updatedAtIso"))
                .or_else(|| millis(string(row, "submittedAtIso")))
                .or_else(|| {
                    row["answers"]
                        .as_array()?
                        .iter()
                        .find_map(|answer| millis(string(answer, "submittedAtIso")))
                })
        })
        .filter(|n| *n > 0)
        .max()
}
#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Item {
    event_id: String,
    title: String,
    subtitle: String,
    timeframe: String,
    image_url: String,
    start_at_ms: i64,
    pending_cards: usize,
    total_cards: usize,
    is_removed: bool,
    is_feedbacked: bool,
    feedbacked_at_ms: Option<i64>,
    removed_at_ms: Option<i64>,
    is_own_event: bool,
}
impl Item {
    fn new(event: &Document) -> Self {
        Self {
            event_id: text(event, "sourceId").into(),
            title: text(event, "title").into(),
            subtitle: text(event, "subtitle").into(),
            timeframe: text(event, "timeframe").into(),
            image_url: text(event, "imageUrl").into(),
            start_at_ms: millis(text(event, "startAtIso")).unwrap_or_default(),
            ..Default::default()
        }
    }
    fn date(&self, filter: &str) -> i64 {
        if filter == "removed"
            && let Some(n) = self.removed_at_ms.filter(|n| *n > 0)
        {
            return n;
        }
        if matches!(filter, "feedbacked" | "removed")
            && let Some(n) = self.feedbacked_at_ms.filter(|n| *n > 0)
        {
            return n;
        }
        self.start_at_ms.max(0)
    }
    fn compare(&self, other: &Self, filter: &str) -> Ordering {
        let (x, y) = (self.date(filter), other.date(filter));
        if (x == 0) != (y == 0) {
            return y.cmp(&x);
        }
        let mut order = x
            .cmp(&y)
            .then_with(|| self.title.encode_utf16().cmp(other.title.encode_utf16()));
        if matches!(filter, "feedbacked" | "removed") {
            return order.reverse();
        }
        if filter == "own-events" {
            order = order
                .then_with(|| other.total_cards.cmp(&self.total_cards))
                .then_with(|| other.feedbacked_at_ms.cmp(&self.feedbacked_at_ms));
        }
        order
    }
}

pub async fn page(db: &Database, profile: &Document, q: PageQuery) -> Result<Value, StatusCode> {
    const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;
    let user = text(profile, "userId");
    let filter = match q.filter.as_deref().unwrap_or_default().trim() {
        f @ ("own-events" | "removed" | "feedbacked") => f,
        _ => "pending",
    };
    let campaign = q.campaign_id.as_deref().unwrap_or_default();
    let candidates = feedback_events(db, user, false, campaign, None)
        .await
        .map_err(|_| STORAGE)?;
    let owned = feedback_events(db, user, true, campaign, None)
        .await
        .map_err(|_| STORAGE)?;
    let cards = cards_by_event(db, profile, &candidates)
        .await
        .map_err(|_| STORAGE)?;
    let state = snapshot(query_states(db, user).await.map_err(|_| STORAGE)?);
    let received = received_by_event(db, user, &owned)
        .await
        .map_err(|_| STORAGE)?;
    let entries: HashMap<_, _> = received
        .iter()
        .filter_map(|v| Some((string(v, "eventId"), v["entries"].as_array()?.as_slice())))
        .collect();
    let mut all = vec![];
    for event in &candidates {
        let mut item = Item::new(event);
        let id = &item.event_id;
        let Some(list) = cards.get(id).filter(|v| !v.is_empty()) else {
            continue;
        };
        item.total_cards = list.len();
        if !state.submitted_events_by_id.contains_key(id) {
            item.pending_cards = list
                .iter()
                .filter(|c| !state.submitted_cards_by_id.contains_key(string(c, "id")))
                .count();
        }
        item.is_removed = state.removed_events_by_id.contains_key(id);
        item.is_feedbacked = !item.is_removed && item.pending_cards == 0;
        item.feedbacked_at_ms = state.submitted_events_by_id.get(id).and_then(|s| millis(s));
        item.removed_at_ms = state
            .removed_event_dates_by_id
            .get(id)
            .and_then(|s| millis(s));
        all.push(item);
    }
    all.sort_by(|a, b| a.compare(b, "pending"));
    let mut organizer = vec![];
    for event in &owned {
        let mut item = Item::new(event);
        let rows = entries
            .get(item.event_id.as_str())
            .copied()
            .unwrap_or_default();
        item.total_cards = rows.len();
        item.pending_cards = rows.len();
        item.is_own_event = true;
        item.feedbacked_at_ms = latest(rows);
        organizer.push(item);
    }
    organizer.sort_by(|a, b| a.compare(b, "own-events"));
    let mut filtered: Vec<_> = if filter == "own-events" {
        organizer.iter().collect()
    } else {
        all.iter()
            .filter(|row| match filter {
                "feedbacked" => row.is_feedbacked,
                "removed" => row.is_removed,
                _ => !row.is_removed && row.pending_cards > 0,
            })
            .collect()
    };
    if matches!(filter, "removed" | "feedbacked") {
        filtered.sort_by(|a, b| a.compare(b, filter));
    }
    let size = q.page_size.unwrap_or(1).clamp(1, 50) as usize;
    let offset = q.page.unwrap_or(0).max(0) as u64 * size as u64;
    let start = offset.min(filtered.len() as u64) as usize;
    let end = (start + size).min(filtered.len());
    let window = window(
        db,
        profile,
        campaign,
        filter,
        offset.saturating_sub(filtered.len() as u64),
        size - (end - start),
    )
    .await?;
    let empty = Document::new();
    let feedback = profile
        .get_document("activities")
        .and_then(|d| d.get_document("feedbackCounts"))
        .unwrap_or(&empty);
    Ok(
        json!({"items":&filtered[start..end],"total":filtered.len() as i64+window.total,"allItems":all,"organizerItems":organizer,"receivedEvents":received,"state":state,"counts":counters(feedback,"ownEvents pending feedbacked removed"),"evaluations":window.items,"evaluationCounts":window.counts}),
    )
}
