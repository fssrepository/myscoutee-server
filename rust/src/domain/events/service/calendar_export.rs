use super::{
    activities_members::text, activity_event_lists::calendar_items, event_ownership::stored_status,
};
use crate::domain::events::dto::events_dtos::Event;
use axum::http::StatusCode;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use mongodb::{Database, bson::Document};
use myscoutee_base::common::parse_instant;
use std::collections::HashSet;
use time::{OffsetDateTime, UtcOffset};

fn held(status: &str) -> bool {
    matches!(status, "under-review" | "blocked" | "rejected")
}
pub(super) fn calendar_active(row: &Document) -> bool {
    stored_status(row) == "A"
        && text(row, "cancelledAtIso").is_empty()
        && !held(text(row, "moderationStatus"))
}

pub async fn export_calendar(
    db: &Database,
    user: &Document,
    now: OffsetDateTime,
) -> Result<String, StatusCode> {
    let records = calendar_items(db, user, now).await?;
    Ok(render(text(user, "userId"), &records, now))
}

fn escape(s: &str) -> String {
    let mut out = String::new();
    for c in s.replace("\r\n", "\n").chars() {
        match c {
            '\r' | '\n' => out.push_str("\\n"),
            '\\' | ';' | ',' => {
                out.push('\\');
                out.push(c);
            }
            '\t' => out.push(c),
            '\0'..='\x1f' | '\x7f' => {}
            _ => out.push(c),
        }
    }
    out
}

// RFC 5545 counts the continuation space in the 75-byte limit.
fn line(out: &mut String, value: &str) {
    let mut octets = 0;
    for c in value.chars() {
        if octets + c.len_utf8() > 75 {
            out.push_str("\r\n ");
            octets = 1;
        }
        out.push(c);
        octets += c.len_utf8();
    }
    out.push_str("\r\n");
}

fn ics_time(t: OffsetDateTime) -> String {
    let t = t.to_offset(UtcOffset::UTC);
    format!(
        "{:04}{:02}{:02}T{:02}{:02}{:02}Z",
        t.year(),
        t.month() as u8,
        t.day(),
        t.hour(),
        t.minute(),
        t.second()
    )
}

fn render(actor: &str, records: &[Event], now: OffsetDateTime) -> String {
    let mut seen = HashSet::new();
    let mut items = Vec::new();
    for event in records {
        let owner = event.creator_user_id.as_deref() == Some(actor)
            || event.organizer_user_id.as_deref() == Some(actor);
        if event.status != "A"
            || event.cancelled
            || held(
                event
                    .moderation_status
                    .as_deref()
                    .unwrap_or_default()
                    .trim(),
            )
            || !owner && event.current_user_membership_status != "accepted"
        {
            continue;
        }
        let Some(id) = event.id.as_deref().map(str::trim).filter(|v| !v.is_empty()) else {
            continue;
        };
        let Some(start) = event.start_at_iso.as_deref().and_then(parse_instant) else {
            continue;
        };
        let Some(end) = event.end_at_iso.as_deref().and_then(parse_instant) else {
            continue;
        };
        if end > start && end > now && seen.insert(id) {
            items.push((start, end, id, event));
        }
    }
    if items.is_empty() {
        return String::new();
    }
    items.sort_by_key(|v| v.0);
    let mut out = String::new();
    for header in [
        "BEGIN:VCALENDAR",
        "VERSION:2.0",
        "PRODID:-//MyScoutee//Calendar Export//EN",
        "CALSCALE:GREGORIAN",
    ] {
        line(&mut out, header);
    }
    let stamp = ics_time(now);
    for (start, end, id, event) in items {
        let uid = URL_SAFE_NO_PAD.encode(format!("myscoutee:event:{id}"));
        let title = escape(&event.title);
        for value in [
            "BEGIN:VEVENT",
            &format!("UID:{uid}@myscoutee"),
            &format!("DTSTAMP:{stamp}"),
            &format!("DTSTART:{}", ics_time(start)),
            &format!("DTEND:{}", ics_time(end)),
            &format!("SUMMARY:{title}"),
            &format!("LOCATION:{}", escape(&event.location)),
            "STATUS:CONFIRMED",
            "BEGIN:VALARM",
            "ACTION:DISPLAY",
            "TRIGGER:PT0S",
            &format!("DESCRIPTION:{title}"),
            "END:VALARM",
            "END:VEVENT",
        ] {
            line(&mut out, value);
        }
    }
    line(&mut out, "END:VCALENDAR");
    out
}
