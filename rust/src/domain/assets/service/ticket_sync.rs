use super::super::dto::assets_dtos::TicketSync;
use serde_json::{Value, json};
use std::collections::HashMap;

fn identity(row: &Value) -> String {
    format!(
        "{}:{}",
        row["type"].as_str().unwrap_or(""),
        row["id"].as_str().unwrap_or("")
    )
}

pub fn sync_tickets(rows: &[Value], request: TicketSync) -> Value {
    let limit = request.limit.unwrap_or(18).clamp(1, 100) as usize;
    let tail = request.loaded_tail.and_then(|t| t.id).unwrap_or_default();
    let mut loaded = 0;
    let mut current = HashMap::new();
    for (i, row) in rows.iter().enumerate() {
        let id = identity(row);
        if id == tail.trim() {
            loaded = i + 1
        }
        current.insert(id, row);
    }
    let mut ids = Vec::new();
    let mut known = HashMap::new();
    for item in request.known_items.unwrap_or_default().iter().flatten() {
        let id = item.id.as_deref().unwrap_or("").trim();
        if id.is_empty() {
            continue;
        }
        if known
            .insert(
                id.to_owned(),
                item.revision.as_deref().unwrap_or("").trim().to_owned(),
            )
            .is_none()
        {
            ids.push(id.to_owned())
        }
    }
    let mut removed = Vec::new();
    let mut changed = Vec::new();
    for id in &ids {
        if let Some(&row) = current.get(id) {
            if row["revision"].as_str().unwrap_or("").trim() != known[id] {
                changed.push(row)
            }
        } else {
            removed.push(id)
        }
    }
    changed.extend(
        rows.iter()
            .take(loaded.max(ids.len()) + limit)
            .filter(|r| !known.contains_key(&identity(r))),
    );
    json!({"upserts":changed,"removedIds":removed,"total":rows.len()})
}
