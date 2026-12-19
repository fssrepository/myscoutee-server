use crate::domain::assets::dto::assets_dtos::{
    AssetAvailabilityQuery, AssetOccupancyPage, AssetOccupancyRow, AssetOccupancyStat,
};
use chrono::{Datelike, Duration, NaiveDate as Date, NaiveDateTime as DateTime};
use mongodb::bson::Document;
use myscoutee_base::{common::util::parse_exact_instant, domain::accounts::count};

fn text<'a>(row: &'a Document, key: &str) -> &'a str {
    row.get_str(key).unwrap_or_default().trim()
}
fn optional(value: &str) -> Option<String> {
    (!value.is_empty()).then(|| value.to_owned())
}
fn date_only(s: &str) -> Option<Date> {
    s.trim().get(..10)?.parse().ok()
}
fn date_time(s: &str) -> Option<DateTime> {
    let s = s.trim();
    if let Some(t) = parse_exact_instant(s) {
        return chrono::DateTime::from_timestamp(t.unix_timestamp(), t.nanosecond())
            .map(|v| v.naive_utc());
    }
    let local = s.replace('/', "-");
    local
        .parse()
        .ok()
        .or_else(|| DateTime::parse_from_str(&local, "%Y-%m-%dT%H:%M").ok())
        .or_else(|| date_only(s)?.and_hms_opt(0, 0, 0))
}
fn calendar_day(s: &str) -> Option<Date> {
    date_only(s).or_else(|| date_time(s).map(|t| t.date()))
}

#[derive(Clone, Copy)]
struct DateRange {
    start: Date,
    end: Date,
}
impl DateRange {
    fn day(start: Date) -> Self {
        Self {
            start,
            end: start + Duration::days(1),
        }
    }
    fn overlaps(self, other: Option<Self>) -> bool {
        other.is_some_and(|r| self.start < r.end && r.start < self.end)
    }
    fn query(q: &AssetAvailabilityQuery) -> Option<Self> {
        let end = calendar_day(&q.range_end);
        let Some(start) = calendar_day(&q.range_start).or(end) else {
            return date_only(&q.date_iso).map(Self::day);
        };
        let Some(mut end) = end else {
            return Some(Self::day(start));
        };
        // A date-only rangeEnd includes that day. A timestamp marks the exclusive boundary.
        if q.range_end.trim().len() == 10 {
            end += Duration::days(1)
        }
        Some(if end < start {
            Self {
                start: end,
                end: start,
            }
        } else if end == start {
            Self::day(start)
        } else {
            Self { start, end }
        })
    }
}
struct Request<'a> {
    source: &'a Document,
    booking: &'a Document,
    id: String,
    window: String,
    days: Option<DateRange>,
    start: Option<DateTime>,
    end: Option<DateTime>,
    manual: bool,
    pending: bool,
    quantity: i64,
    capacity: i64,
}
impl<'a> Request<'a> {
    fn new(row: &'a Document, empty: &'a Document) -> Self {
        let booking = row.get_document("booking").ok();
        let b = booking.unwrap_or(empty);
        let id = row
            .get_object_id("_id")
            .map(|v| v.to_hex())
            .unwrap_or_else(|_| text(row, "_id").into());
        let manual = text(row, "requestKind") == "manual";
        let mut s = text(b, "startAtIso");
        if s.is_empty() {
            s = text(row, "requestedAtIso")
        }
        let e = text(b, "endAtIso");
        let start = date_time(s);
        let end = start.map(|v| {
            date_time(e)
                .filter(|&t| t > v)
                .unwrap_or_else(|| v + Duration::days(1))
        });
        let days = booking
            .and_then(|_| calendar_day(s))
            .map(|start| DateRange {
                start,
                end: calendar_day(e)
                    .filter(|&t| t > start)
                    .unwrap_or_else(|| start + Duration::days(1)),
            });
        let window = ["eventId", "subEventId", "slotLabel", "timeframe"]
            .iter()
            .map(|k| text(b, k))
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("|");
        Self {
            source: row,
            booking: b,
            id,
            window,
            days,
            start,
            end,
            manual,
            pending: !manual && text(row, "status") != "accepted",
            quantity: count(b, "quantity").max(1),
            capacity: count(row, "assetCapacity").max(0),
        }
    }
    fn matches(&self, filter: &str, order: &str, now: DateTime) -> bool {
        if order != "all"
            && !self
                .end
                .is_some_and(|end| (end < now) == (order == "earlier"))
        {
            return false;
        }
        match filter {
            "active-items" => !self.pending,
            "borrowed-items" => !self.pending && !self.manual,
            "pending-requests" => self.pending,
            _ => true,
        }
    }
    fn overlaps(&self, other: &Self) -> bool {
        self.id == other.id
            || match (self.days, other.days) {
                (Some(d), Some(r)) => d.overlaps(Some(r)),
                _ => !self.window.is_empty() && self.window == other.window,
            }
    }
    fn bucket(&self) -> u8 {
        if self.pending {
            0
        } else if self.manual {
            2
        } else {
            1
        }
    }
    fn day(&self) -> Option<Date> {
        self.days
            .map(|r| r.start)
            .or_else(|| calendar_day(text(self.source, "requestedAtIso")))
    }
    fn menu(&self) -> Vec<String> {
        let scoped = !text(self.booking, "eventId").is_empty()
            && !text(self.booking, "subEventId").is_empty();
        if self.pending {
            vec!["accept".into(), "remove".into()]
        } else if self.manual && scoped {
            vec!["manage".into()]
        } else if !self.manual
            && !(scoped && text(self.source, "requestKind").eq_ignore_ascii_case("borrow"))
        {
            vec!["makeManager".into()]
        } else {
            vec![]
        }
    }
    fn schedule(&self) -> Option<String> {
        let b = self.booking;
        let (Some(start), Some(end)) = (
            date_time(text(b, "startAtIso")),
            date_time(text(b, "endAtIso")),
        ) else {
            return optional(text(b, "timeframe")).or_else(|| optional(text(b, "slotLabel")));
        };
        let end_format = if start.date() == end.date() {
            "%-I:%M %p"
        } else {
            "%b %-d %-I:%M %p"
        };
        Some(format!(
            "{} - {}",
            start.format("%b %-d %-I:%M %p"),
            end.format(end_format)
        ))
    }
    fn row(&self, c: Counts) -> AssetOccupancyRow {
        let (src, b) = (self.source, self.booking);
        let asset = text(src, "assetId");
        let id = optional(text(src, "requestId")).unwrap_or_else(|| {
            self.id
                .strip_prefix(&format!("{asset}:request:"))
                .unwrap_or(&self.id)
                .trim()
                .into()
        });
        let detail = match text(src, "note") {
            "Awaiting owner confirmation."
            | "Approved and synced with the plan."
            | "Reserved and assigned by the owner."
            | "Borrow request approved by the owner."
            | "Promoted to asset manager." => None,
            s => optional(s),
        };
        let status = if self.manual {
            "assigned"
        } else if self.pending {
            "pending"
        } else {
            "accepted"
        };
        let remaining = self.capacity - c.occupied - if self.pending { self.quantity } else { 0 };
        let start = optional(text(b, "startAtIso"));
        let end = optional(text(b, "endAtIso"));
        let event = text(b, "eventTitle");
        let sub = text(b, "subEventTitle");
        let title = [event, sub]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        AssetOccupancyRow {
            id,
            asset_id: asset.into(),
            owner_user_id: text(src, "ownerUserId").into(),
            user_id: text(src, "userId").into(),
            date_iso: self.days.map(|r| r.start.to_string()).unwrap_or_default(),
            start_at_iso: start.clone(),
            end_at_iso: end.clone(),
            title: text(src, "name").into(),
            subtitle: optional(&title),
            detail,
            schedule_label: self.schedule(),
            avatar_initials: optional(text(src, "initials")),
            avatar_url: None,
            gender: if text(src, "gender") == "man" {
                "man"
            } else {
                "woman"
            }
            .into(),
            status: status.into(),
            request_kind: if self.manual { "manual" } else { "borrow" }.into(),
            quantity: self.quantity,
            occupied: c.occupied,
            capacity: self.capacity,
            remaining,
            pending_count: c.pending,
            pending_quantity: c.quantity,
            event_id: optional(text(b, "eventId")),
            event_title: optional(event),
            sub_event_id: optional(text(b, "subEventId")),
            sub_event_title: optional(sub),
            sub_event_start_at_iso: start,
            sub_event_end_at_iso: end,
            menu_actions: self.menu(),
            workspace_group_id: None,
            workspace_group_name: None,
        }
    }
}
#[derive(Default, Clone, Copy)]
struct Counts {
    occupied: i64,
    pending: i64,
    quantity: i64,
    items: i64,
}
impl Counts {
    fn in_scope<'a, 'b: 'a>(rows: impl Iterator<Item = &'a Request<'b>>) -> Self {
        let mut c = Self::default();
        for r in rows {
            c.items += 1;
            if r.pending {
                c.pending += 1;
                c.quantity += r.quantity
            } else if r.manual {
                c.occupied += 1
            } else {
                c.occupied += r.quantity
            }
        }
        c
    }
}

fn bounds(
    q: &AssetAvailabilityQuery,
    total: usize,
    default_size: i32,
) -> (std::ops::Range<usize>, Option<String>) {
    let size = q.page_size.unwrap_or(default_size).clamp(1, 120) as usize;
    let start = q
        .cursor
        .trim()
        .parse::<i32>()
        .ok()
        .filter(|&n| n >= 0)
        .map(|n| n as usize)
        .unwrap_or_else(|| (q.page.unwrap_or_default().max(0) as usize).saturating_mul(size))
        .min(total);
    let end = (start + size).min(total);
    (start..end, (end < total).then(|| end.to_string()))
}

pub fn occupancy_page(
    rows: &[Document],
    q: &AssetAvailabilityQuery,
    now: DateTime,
) -> AssetOccupancyPage<AssetOccupancyRow> {
    let order = if q.order.trim() == "earlier" {
        "earlier"
    } else {
        "later"
    };
    let scope = DateRange::query(q);
    let empty = Document::new();
    let source: Vec<_> = rows.iter().map(|r| Request::new(r, &empty)).collect();
    let mut selected: Vec<_> = source
        .iter()
        .filter(|r| {
            r.matches(q.filter.trim(), order, now) && scope.is_none_or(|d| d.overlaps(r.days))
        })
        .collect();
    selected.sort_by(|a, b| {
        let key = |v: &Request| (v.day(), v.start.map(|t| t.and_utc().timestamp_millis()));
        let by_time = key(a).cmp(&key(b));
        let sorted = if order == "earlier" {
            by_time.reverse()
        } else {
            by_time
        };
        sorted
            .then_with(|| a.bucket().cmp(&b.bucket()))
            .then_with(|| a.id.cmp(&b.id))
    });
    let total = selected.len();
    let (range, next_cursor) = bounds(q, total, 20);
    // Filters select visible rows. Capacity still reflects all overlapping requests.
    let counts = scope.map(|d| Counts::in_scope(source.iter().filter(|r| d.overlaps(r.days))));
    let items = selected[range]
        .iter()
        .map(|r| {
            let c =
                counts.unwrap_or_else(|| Counts::in_scope(source.iter().filter(|v| r.overlaps(v))));
            r.row(c)
        })
        .collect();
    AssetOccupancyPage {
        items,
        total,
        next_cursor,
    }
}

pub fn occupancy_stats_page(
    owner: &str,
    asset: &str,
    rows: &[Document],
    q: &AssetAvailabilityQuery,
    now: DateTime,
) -> AssetOccupancyPage<AssetOccupancyStat> {
    let order = match q.order.trim() {
        o @ ("earlier" | "later") => o,
        _ => "all",
    };
    let mut start = date_only(&q.range_start).unwrap_or_else(|| now.date().with_day(1).unwrap());
    let mut end = date_only(&q.range_end)
        .unwrap_or_else(|| start.with_day(1).unwrap() + chrono::Months::new(1) - Duration::days(1));
    if end < start {
        std::mem::swap(&mut start, &mut end)
    }
    let total = (end - start).num_days() as usize + 1;
    let (range, next_cursor) = bounds(q, total, 60);
    let empty = Document::new();
    let source: Vec<_> = rows
        .iter()
        .map(|r| Request::new(r, &empty))
        .filter(|r| r.matches(q.filter.trim(), order, now))
        .collect();
    let capacity = source
        .iter()
        .map(|r| r.capacity)
        .find(|&n| n > 0)
        .unwrap_or_default();
    let items = range
        .map(|i| {
            let offset = Duration::days(i as i64);
            let day = if order == "earlier" {
                end - offset
            } else {
                start + offset
            };
            let span = DateRange::day(day);
            let c = Counts::in_scope(source.iter().filter(|r| span.overlaps(r.days)));
            AssetOccupancyStat {
                id: format!("{asset}:{day}"),
                asset_id: asset.into(),
                owner_user_id: owner.into(),
                date_iso: day.to_string(),
                start_at_iso: format!("{day}T00:00"),
                end_at_iso: format!("{}T00:00", span.end),
                occupied: c.occupied,
                capacity,
                pending_count: c.pending,
                pending_quantity: c.quantity,
                item_count: c.items,
            }
        })
        .collect();
    AssetOccupancyPage {
        items,
        total,
        next_cursor,
    }
}
