use crate::{
    common::dto::shared_dtos::{EventSlotTemplate, SubEventDefinition, SubEventItem},
    domain::events::{
        algorithm::tournament_group_count_policy::count_for_incoming,
        dto::events_dtos::{EventDetail, EventSubEventsSlot},
    },
};
use myscoutee_base::common::{iso, parse_exact_instant};
use time::{Date, Duration, OffsetDateTime, UtcOffset};

pub fn slot_occurrence_starts(
    frequency: &str,
    template: OffsetDateTime,
    from: OffsetDateTime,
    to: OffsetDateTime,
) -> Vec<OffsetDateTime> {
    let template = template.to_offset(UtcOffset::UTC);
    let from = from.to_offset(UtcOffset::UTC);
    let frequency = frequency.trim().to_ascii_lowercase();
    if matches!(frequency.as_str(), "" | "one-time" | "custom") {
        return if template >= from && template <= to {
            vec![template]
        } else {
            Vec::new()
        };
    }
    let mut rows = Vec::new();
    let mut day = from.date().with_time(template.time()).assume_utc();
    while day <= to {
        let matches = match frequency.as_str() {
            "daily" => true,
            "weekly" => day.weekday() == template.weekday(),
            "bi-weekly" | "biweekly" => {
                day >= template && (day.date() - template.date()).whole_days() % 14 == 0
            }
            "monthly" | "yearly" | "annual" | "annually" => {
                (frequency == "monthly" || day.month() == template.month())
                    && day.day()
                        == template
                            .day()
                            .min(time::util::days_in_month(day.month(), day.year()))
            }
            _ => false,
        };
        if matches && day >= from {
            rows.push(day)
        }
        let Some(next) = day.checked_add(Duration::DAY) else {
            break;
        };
        day = next;
    }
    rows
}
pub fn slot_anchor_date(
    start: OffsetDateTime,
    template: OffsetDateTime,
    parent: OffsetDateTime,
) -> Date {
    (start - Duration::minutes((template - parent).whole_minutes())).date()
}

fn slot_definitions(
    parent: &EventDetail,
    template: Option<&EventSlotTemplate>,
) -> Vec<SubEventDefinition> {
    if !parent.sub_events_enabled {
        return Vec::new();
    }
    if parent.mode != "Mingle" {
        return template
            .and_then(|t| t.sub_event_definitions.as_ref())
            .filter(|v| !v.is_empty())
            .unwrap_or(&parent.sub_event_definitions)
            .clone();
    }
    let m = parent.mingle_configuration.clone().unwrap_or_default();
    let size = m.group_size.unwrap_or(4).clamp(2, 20);
    let rounds = m.planned_rounds.unwrap_or(4).clamp(1, 100);
    let minutes = m.round_duration_minutes.unwrap_or(20).clamp(1, 240);
    let pause = m.break_duration_minutes.unwrap_or(5).clamp(0, 60);
    (1..=rounds)
        .map(|n| SubEventDefinition {
            id: Some(format!("mingle-round-{n}")),
            name: Some(format!("Round {n}")),
            description: Some("Table assignment round".into()),
            timing: Some("After".into()),
            offset_minutes: Some(if n == 1 { 0 } else { pause }),
            duration_minutes: Some(minutes),
            location: Some(String::new()),
            tournament_group_capacity_min: Some(size),
            tournament_group_capacity_max: Some(size),
            optional: Some(false),
            capacity_min: Some(0),
            capacity_max: Some(0),
            icon: Some("table_restaurant".into()),
            ..Default::default()
        })
        .collect()
}
struct StageEntry {
    definition: SubEventDefinition,
    id: String,
    start: i32,
    duration: i32,
    groups: i32,
    tournament: bool,
}
fn stage_timeline(items: Vec<SubEventDefinition>, mut capacity: i32) -> (Vec<StageEntry>, i64) {
    let (mut start, mut end, mut minutes) = (0i32, 0i32, 0i64);
    let entries = items
        .into_iter()
        .enumerate()
        .map(|(i, d)| {
            let offset = d.offset_minutes.unwrap_or_default().max(0);
            let duration = d.duration_minutes.unwrap_or_default().max(0);
            let timing = d.timing.as_deref().unwrap_or_default().trim();
            start =
                if timing.eq_ignore_ascii_case("before") || timing.eq_ignore_ascii_case("after") {
                    end
                } else {
                    start
                }
                .wrapping_add(offset);
            end = start.wrapping_add(duration);
            minutes = minutes.max(i64::from(start) + i64::from(duration));
            let low = d.tournament_group_capacity_min.unwrap_or_default();
            let high = d.tournament_group_capacity_max.unwrap_or_default();
            let tournament = d.optional != Some(true)
                && (low > 0
                    || high > 0
                    || matches!(
                        d.tournament_leaderboard_type.as_deref(),
                        Some("Score" | "Fifa")
                    ));
            let groups =
                count_for_incoming(low, high, capacity, d.capacity_max.unwrap_or_default());
            if tournament && groups > 0 {
                capacity =
                    groups.wrapping_mul(d.tournament_advance_per_group.unwrap_or_default().max(0))
            }
            let id =
                d.id.as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("subevent-{}", i + 1));
            StageEntry {
                definition: d,
                id,
                start,
                duration,
                groups,
                tournament,
            }
        })
        .collect();
    (entries, minutes)
}

pub(crate) fn slot_date(s: &str) -> Option<OffsetDateTime> {
    let s = s.trim();
    parse_exact_instant(s).or_else(|| match s.len() {
        10 => parse_exact_instant(&format!("{s}T00:00:00Z")),
        16 => parse_exact_instant(&format!("{s}:00Z")),
        _ => parse_exact_instant(&format!("{s}Z")),
    })
}
fn empty_stage() -> SubEventItem {
    SubEventItem {
        members_accepted: Some(0),
        members_pending: Some(0),
        cars_pending: Some(0),
        accommodation_pending: Some(0),
        supplies_pending: Some(0),
        cars_accepted: Some(0),
        accommodation_accepted: Some(0),
        supplies_accepted: Some(0),
        groups: Some(Vec::new()),
        ..Default::default()
    }
}

fn stage_items(entries: &[StageEntry], start: Option<OffsetDateTime>) -> Vec<SubEventItem> {
    let start = start.unwrap_or_else(OffsetDateTime::now_utc);
    let start = start
        .replace_nanosecond(u32::from(start.millisecond()) * 1_000_000)
        .unwrap_or(start);
    entries
        .iter()
        .map(|e| {
            let d = &e.definition;
            let from = start.saturating_add(Duration::minutes(i64::from(e.start)));
            let to = from.saturating_add(Duration::minutes(i64::from(e.duration)));
            SubEventItem {
                id: Some(e.id.clone()),
                name: d.name.clone(),
                description: d.description.clone(),
                start_at: Some(iso(from)),
                end_at: Some(iso(to)),
                location: d.location.clone(),
                optional: d.optional,
                pricing: d.pricing.clone(),
                capacity_min: d.capacity_min,
                capacity_max: d.capacity_max,
                tournament_group_capacity_min: d.tournament_group_capacity_min,
                tournament_group_capacity_max: d.tournament_group_capacity_max,
                tournament_leaderboard_type: d.tournament_leaderboard_type.clone(),
                tournament_advance_per_group: d.tournament_advance_per_group,
                slot_start_offset_minutes: Some(e.start),
                slot_duration_minutes: Some(e.duration),
                groups_count: Some(e.groups),
                stage_status: e.tournament.then(|| "RS".into()),
                stage_status_reason: e.tournament.then(|| "awaiting-tournament-start".into()),
                ..empty_stage()
            }
        })
        .collect()
}
pub fn main_event_item(
    parent: &EventDetail,
    event_id: &str,
    source_id: &str,
    from: &str,
    to: &str,
) -> SubEventItem {
    SubEventItem {
        id: Some(format!("main-event:{source_id}")),
        name: Some(parent.title.clone()),
        description: Some(parent.subtitle.clone()),
        location: Some(parent.location.clone()),
        start_at: Some(from.to_owned()),
        end_at: Some(to.to_owned()),
        created_by_user_id: Some(parent.creator_user_id.clone()),
        optional: Some(false),
        pricing: parent.pricing.clone(),
        capacity_min: parent.capacity_min.map(|n| n as i32),
        capacity_max: parent.capacity_max.map(|n| n as i32),
        members_accepted: Some(parent.accepted_members as i32),
        members_pending: Some(parent.pending_members as i32),
        groups_count: Some(0),
        groups_pending: Some(0),
        runtime_kind: Some("MAIN_EVENT".into()),
        event_id: Some(event_id.to_owned()),
        ..empty_stage()
    }
}

fn populate_slot(slot: &mut EventSubEventsSlot, parent: &EventDetail, timeline: &[StageEntry]) {
    slot.sub_event_items = stage_items(timeline, slot_date(&slot.start_at));
    if slot.sub_event_items.is_empty()
        && let Some(source) = slot.slot_source_id.as_deref().filter(|v| !v.is_empty())
    {
        let from = if slot.start_at.is_empty() {
            &parent.start_at_iso
        } else {
            &slot.start_at
        };
        let to = if !slot.end_at.is_empty() {
            &slot.end_at
        } else if !parent.end_at_iso.is_empty() {
            &parent.end_at_iso
        } else {
            from
        };
        let mut item = main_event_item(parent, &slot.parent_event_id, source, from, to);
        let minutes = slot_date(from).zip(slot_date(to)).map_or(0, |(a, b)| {
            (b - a).whole_minutes().clamp(0, i32::MAX as i64) as i32
        });
        item.slot_start_offset_minutes = Some(0);
        item.slot_duration_minutes = Some(minutes);
        slot.sub_event_items.push(item);
    }
}

fn template_slot(
    parent: &EventDetail,
    id: &str,
    template: &EventSlotTemplate,
    timeline: &[StageEntry],
    start: OffsetDateTime,
    end: OffsetDateTime,
) -> EventSubEventsSlot {
    let key = template.id.as_deref().unwrap_or_default().trim();
    let source = format!("{id}:slot:{key}:{}", iso(start));
    let timeframe = format!(
        "{} · {:02}:{:02} - {:02}:{:02}",
        start.date(),
        start.hour(),
        start.minute(),
        end.hour(),
        end.minute()
    );
    let mut slot = EventSubEventsSlot {
        id: source.clone(),
        parent_event_id: id.to_owned(),
        slot_source_id: Some(source),
        slot_template_id: Some(key.into()),
        title: Some(parent.title.clone()),
        timeframe: Some(timeframe),
        start_at: iso(start),
        end_at: iso(end),
        ..Default::default()
    };
    populate_slot(&mut slot, parent, timeline);
    slot
}

use crate::domain::events::dto::events_dtos::{EventSubEventsCalendarCell, EventSubEventsQuery};
use axum::http::StatusCode;
use chrono::{NaiveDate, NaiveDateTime};
use chrono_tz::Tz;
use myscoutee_base::common::resolve_local_time;
use std::collections::HashSet;

pub struct SlotQuery {
    pub query: EventSubEventsQuery,
    pub calendar: bool,
    past: bool,
    first: Option<NaiveDateTime>,
    last: Option<NaiveDateTime>,
    from: Option<OffsetDateTime>,
    until: Option<OffsetDateTime>,
    zone: Tz,
    now: OffsetDateTime,
}
fn civil_date(raw: Option<&str>) -> Option<NaiveDateTime> {
    let v = slot_date(raw?)?;
    NaiveDate::from_ymd_opt(v.year(), v.month() as u32, u32::from(v.day()))?.and_hms_opt(0, 0, 0)
}
fn local_instant(wall: NaiveDateTime, zone: Tz) -> Option<OffsetDateTime> {
    OffsetDateTime::from_unix_timestamp(resolve_local_time(wall, zone, None)?.timestamp()).ok()
}
impl SlotQuery {
    pub fn new(q: EventSubEventsQuery, now: OffsetDateTime) -> Result<Self, StatusCode> {
        let calendar =
            q.calendar_cell_limit.is_some() && matches!(q.view.as_deref(), Some("month" | "week"));
        let past = q
            .order
            .as_deref()
            .is_some_and(|s| s.trim().eq_ignore_ascii_case("past"));
        let first = civil_date(q.range_start.as_deref());
        let last = civil_date(q.range_end.as_deref());
        if calendar
            && (!matches!(q.calendar_cell_limit, Some(1..=20))
                || !first
                    .zip(last)
                    .is_some_and(|(a, b)| (0..42).contains(&(b - a).num_days())))
        {
            return Err(StatusCode::BAD_REQUEST);
        }
        let zone = match q.calendar_time_zone.as_deref().unwrap_or_default().trim() {
            "" => Tz::UTC,
            _ if first.is_none() && last.is_none() => Tz::UTC,
            name => name.parse::<Tz>().map_err(|_| StatusCode::BAD_REQUEST)?,
        };
        let from = first.and_then(|t| local_instant(t, zone));
        let until = last
            .and_then(|t| local_instant(t + chrono::Duration::days(1), zone))
            .map(|t| t - Duration::MILLISECOND);
        let now = now
            .replace_nanosecond(u32::from(now.millisecond()) * 1_000_000)
            .unwrap_or(now);
        Ok(Self {
            query: q,
            calendar,
            past,
            first,
            last,
            from,
            until,
            zone,
            now,
        })
    }
    fn matches(&self, start: Option<OffsetDateTime>, end: Option<OffsetDateTime>) -> bool {
        let Some(end) = end
            .filter(|t| t.unix_timestamp_nanos() >= 1_000_000)
            .or(start)
        else {
            return false;
        };
        end.unix_timestamp_nanos() >= 1_000_000
            && self.past
                == (end.unix_timestamp_nanos() / 1_000_000
                    <= self.now.unix_timestamp_nanos() / 1_000_000)
            && self.from.is_none_or(|t| end >= t)
            && self.until.is_none_or(|t| start.is_some_and(|s| s <= t))
    }
    pub fn overlaps(&self, slot: &EventSubEventsSlot) -> bool {
        let Some(start) = slot_date(&slot.start_at) else {
            return false;
        };
        let end = slot_date(&slot.end_at).unwrap_or(start);
        self.until.is_none_or(|t| start <= t)
            && self
                .from
                .is_none_or(|t| end > t || (end <= start && start >= t))
    }
    // A slot spanning a busy and a sparse cell still needs its detailed record.
    pub fn compact(&self, slots: &mut Vec<EventSubEventsSlot>) -> Vec<EventSubEventsCalendarCell> {
        let mut cells = Vec::new();
        if !self.calendar {
            return cells;
        }
        let (Some(mut wall), Some(last), Some(limit)) =
            (self.first, self.last, self.query.calendar_cell_limit)
        else {
            return cells;
        };
        let step = chrono::Duration::hours(if self.query.view.as_deref() == Some("week") {
            1
        } else {
            24
        });
        let ranges: Vec<_> = slots
            .iter()
            .filter_map(|s| {
                let a = slot_date(&s.start_at)?;
                Some((&s.id, a, slot_date(&s.end_at).unwrap_or(a)))
            })
            .collect();
        let mut detailed = HashSet::new();
        while wall < last + chrono::Duration::days(1) {
            let from = local_instant(wall, self.zone);
            wall += step;
            let (Some(start), Some(end)) = (from, local_instant(wall, self.zone)) else {
                continue;
            };
            if end <= start {
                continue;
            }
            let matches: Vec<_> = ranges
                .iter()
                .filter(|(_, a, b)| *a < end && (*b > start || (*b <= *a && *a >= start)))
                .map(|(id, _, _)| *id)
                .collect();
            if matches.len() > limit as usize {
                cells.push(EventSubEventsCalendarCell {
                    start_at: iso(start),
                    end_at: iso(end),
                    count: matches.len(),
                })
            } else {
                detailed.extend(matches.into_iter().cloned())
            }
        }
        slots.retain(|s| detailed.contains(&s.id));
        cells
    }
}

use crate::domain::events::dto::events_dtos::EventSubEventsResult;
use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap};

// Each index refers to the original day, including after a shorter month.
struct Recurrence {
    start: OffsetDateTime,
    days: i64,
    months: i32,
}
impl Recurrence {
    fn new(frequency: &str, start: OffsetDateTime) -> Self {
        let (days, months) = match frequency.trim().to_ascii_lowercase().as_str() {
            "daily" => (1, 0),
            "weekly" => (7, 0),
            "biweekly" | "bi-weekly" => (14, 0),
            "monthly" => (0, 1),
            "yearly" | "annual" | "annually" => (0, 12),
            _ => (0, 0),
        };
        Self {
            start,
            days,
            months,
        }
    }
    fn at(&self, index: i64) -> Option<OffsetDateTime> {
        if self.months == 0 {
            return self.start.checked_add(Duration::days(index * self.days));
        }
        let total =
            self.start.year() * 12 + self.start.month() as i32 - 1 + self.months * (index as i32);
        let year = total.div_euclid(12);
        let month = time::Month::try_from((total.rem_euclid(12) + 1) as u8).ok()?;
        let day = self.start.day().min(time::util::days_in_month(month, year));
        Some(
            self.start
                .replace_date(Date::from_calendar_date(year, month, day).ok()?),
        )
    }
    fn index(&self, target: OffsetDateTime, after: bool) -> i64 {
        let mut i = if self.days != 0 {
            (target.date() - self.start.date()).whole_days() / self.days
        } else if self.months != 0 {
            i64::from(
                ((target.year() - self.start.year()) * 12 + target.month() as i32
                    - self.start.month() as i32)
                    / self.months,
            )
        } else {
            0
        };
        if self.days == 14 {
            i = i.max(0)
        }
        if let Some(t) = self.at(i) {
            if after && t < target {
                i += 1
            } else if !after && t > target {
                i -= 1
            }
        }
        i
    }
    fn duration(&self, minutes: i64, from: OffsetDateTime, to: OffsetDateTime) -> Duration {
        if minutes > 0 || to <= from {
            return Duration::minutes(minutes);
        }
        if self.days == 0 && self.months == 0 {
            return Duration::minutes((to - self.start).whole_minutes().max(0));
        }
        let n = (to.time() - from.time()).whole_minutes();
        Duration::minutes(if n <= 0 { n + 1440 } else { n })
    }
}
struct OccurrencePlan<'a> {
    recurrence: Recurrence,
    template: &'a EventSlotTemplate,
    timeline: Vec<StageEntry>,
    duration: Duration,
    first: i64,
    last: i64,
    removed: HashSet<i64>,
    overridden: bool,
}
impl OccurrencePlan<'_> {
    fn exclude(&mut self, dates: &HashSet<Date>, parent: OffsetDateTime) {
        let shift = Duration::minutes((self.recurrence.start - parent).whole_minutes());
        for day in dates {
            let Some(target) = day.with_time(parent.time()).assume_utc().checked_add(shift) else {
                continue;
            };
            let i = self.recurrence.index(target, true);
            for j in self.first.max(i - 1)..=self.last.min(i + 1) {
                if let Some(t) = self.recurrence.at(j)
                    && slot_anchor_date(t, self.recurrence.start, parent) == *day
                {
                    self.removed.insert(j);
                }
            }
        }
    }
    fn cursor(&self, plan: usize, mut index: i64, past: bool) -> Option<Occurrence<'_>> {
        while index >= self.first && index <= self.last {
            if !self.removed.contains(&index) {
                let key = if self.overridden {
                    ""
                } else {
                    self.template.id.as_deref().unwrap_or_default().trim()
                };
                return Some(Occurrence {
                    plan,
                    index,
                    start: self.recurrence.at(index)?,
                    key,
                    past,
                });
            }
            index += if past { -1 } else { 1 };
        }
        None
    }
}
struct Occurrence<'a> {
    plan: usize,
    index: i64,
    start: OffsetDateTime,
    key: &'a str,
    past: bool,
}
impl Ord for Occurrence<'_> {
    fn cmp(&self, other: &Self) -> Ordering {
        let order = (self.start, self.key).cmp(&(other.start, other.key));
        if self.past { order } else { order.reverse() }
    }
}
impl PartialOrd for Occurrence<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl PartialEq for Occurrence<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for Occurrence<'_> {}

impl SlotQuery {
    fn plans<'a>(&self, parent: &'a EventDetail) -> Vec<OccurrencePlan<'a>> {
        let (Some(from), Some(until)) = (
            slot_date(&parent.start_at_iso),
            slot_date(&parent.end_at_iso),
        ) else {
            return vec![];
        };
        if until < from {
            return vec![];
        }
        let dates: HashSet<_> = parent
            .slot_templates
            .iter()
            .filter_map(|t| slot_date(t.override_date.as_deref()?).map(|v| v.date()))
            .collect();
        let mut plans = Vec::new();
        for template in &parent.slot_templates {
            if template.closed == Some(true) {
                continue;
            }
            let Some(start) = template.start_at.as_deref().and_then(slot_date) else {
                continue;
            };
            let (timeline, minutes) = stage_timeline(
                slot_definitions(parent, Some(template)),
                parent.capacity_max.unwrap_or_default() as i32,
            );
            let recurrence = Recurrence::new(&parent.frequency, start);
            let duration = recurrence.duration(minutes, from, until);
            let overridden = template
                .override_date
                .as_deref()
                .and_then(slot_date)
                .is_some();
            let mut p = OccurrencePlan {
                recurrence,
                template,
                timeline,
                duration,
                first: 0,
                last: 0,
                removed: HashSet::new(),
                overridden,
            };
            if overridden {
                if let Some(end) = start.checked_add(duration)
                    && start >= from
                    && end <= until
                    && self.matches(Some(start), Some(end))
                {
                    plans.push(p)
                }
                continue;
            }
            let Some(mut upper) = until.checked_sub(duration) else {
                continue;
            };
            let mut lower = from;
            if let Some(t) = self.from {
                lower = lower.max(t.saturating_sub(duration))
            }
            if let Some(t) = self.until {
                upper = upper.min(t)
            }
            let bound = self.now.saturating_sub(duration);
            if self.past {
                upper = upper.min(bound)
            } else {
                lower = lower.max(bound.saturating_add(Duration::NANOSECOND))
            }
            if upper < lower {
                continue;
            }
            p.first = p.recurrence.index(lower, true);
            p.last = p.recurrence.index(upper, false);
            if p.last < p.first {
                continue;
            }
            p.exclude(&dates, from);
            plans.push(p)
        }
        plans
    }
    fn bounds(&self, total: usize) -> (usize, usize) {
        let size = self.query.page_size.unwrap_or(12).clamp(1, 240) as usize;
        let offset = self
            .query
            .cursor
            .as_deref()
            .and_then(|v| v.trim().parse::<i32>().ok())
            .map(|v| v.max(0) as usize)
            .unwrap_or_else(|| self.query.page.unwrap_or_default().max(0) as usize * size);
        (offset.min(total), size)
    }
    fn template_page(&self, id: &str, parent: &EventDetail, result: &mut EventSubEventsResult) {
        let plans = self.plans(parent);
        let mut queue = BinaryHeap::new();
        for (i, p) in plans.iter().enumerate() {
            result.total = (result.total + (p.last - p.first + 1) as usize - p.removed.len())
                .min(i32::MAX as usize);
            if let Some(c) = p.cursor(i, if self.past { p.last } else { p.first }, self.past) {
                queue.push(c)
            }
        }
        let (offset, size) = self.bounds(result.total);
        let mut position = 0;
        while result.slots.len() < size {
            let Some(c) = queue.pop() else { break };
            let p = &plans[c.plan];
            if position >= offset {
                result.slots.push(template_slot(
                    parent,
                    id,
                    p.template,
                    &p.timeline,
                    c.start,
                    c.start.saturating_add(p.duration),
                ))
            }
            position += 1;
            if let Some(next) =
                p.cursor(c.plan, c.index + if self.past { -1 } else { 1 }, self.past)
            {
                queue.push(next)
            }
        }
        let next = offset + result.slots.len();
        if next < result.total {
            result.next_cursor = Some(next.to_string())
        }
    }
}

impl SlotQuery {
    pub fn page(&self, id: &str, parent: &EventDetail) -> EventSubEventsResult {
        let mut result = EventSubEventsResult {
            mode: parent.mode.clone(),
            ..Default::default()
        };
        let generated = parent.generated
            || !parent.parent_event_id.is_empty()
            || parent.event_type.eq_ignore_ascii_case("slot");
        if !generated && parent.slots_enabled && !parent.slot_templates.is_empty() {
            if self.calendar {
                self.calendar_slots(id, parent, &mut result)
            } else {
                self.template_page(id, parent, &mut result)
            }
        } else if self.matches(
            slot_date(&parent.start_at_iso),
            slot_date(&parent.end_at_iso),
        ) {
            let mut slot = EventSubEventsSlot {
                id: format!("{id}:default"),
                parent_event_id: id.to_owned(),
                start_at: parent.start_at_iso.clone(),
                end_at: parent.end_at_iso.clone(),
                ..Default::default()
            };
            let definitions = if generated {
                slot.id = if parent.id.is_empty() {
                    format!("{id}:slot")
                } else {
                    parent.id.clone()
                };
                slot.slot_source_id = (!parent.id.is_empty()).then(|| parent.id.clone());
                slot.slot_template_id = Some(parent.slot_template_id.clone());
                slot.title = Some(parent.title.clone());
                slot.timeframe = Some(parent.timeframe.clone());
                parent.sub_event_definitions.clone()
            } else {
                slot_definitions(parent, None)
            };
            if generated || !definitions.is_empty() {
                result.total = 1;
                if self.calendar || self.bounds(1).0 == 0 {
                    let (entries, _) =
                        stage_timeline(definitions, parent.capacity_max.unwrap_or_default() as i32);
                    populate_slot(&mut slot, parent, &entries);
                    result.slots.push(slot);
                }
            }
        }
        if !parent.sub_events.is_empty() {
            apply_stage_counters(&mut result.slots, &parent.sub_events)
        }
        result
    }
    fn calendar_slots(&self, id: &str, parent: &EventDetail, result: &mut EventSubEventsResult) {
        let plans = self.plans(parent);
        for overrides in [false, true] {
            for p in plans.iter().filter(|p| p.overridden == overrides) {
                for index in p.first..=p.last {
                    if p.removed.contains(&index) {
                        continue;
                    }
                    let Some(start) = p.recurrence.at(index) else {
                        continue;
                    };
                    let Some(end) = start.checked_add(p.duration) else {
                        continue;
                    };
                    if self.matches(Some(start), Some(end)) {
                        result.slots.push(template_slot(
                            parent,
                            id,
                            p.template,
                            &p.timeline,
                            start,
                            end,
                        ))
                    }
                }
            }
        }
        result.total = result.slots.len();
    }
}
fn apply_stage_counters(slots: &mut [EventSubEventsSlot], items: &[SubEventItem]) {
    let index: HashMap<_, _> = items
        .iter()
        .filter_map(|item| {
            let id = item.id.as_deref()?.trim();
            (!id.is_empty()).then_some((id, item))
        })
        .collect();
    for item in slots.iter_mut().flat_map(|slot| &mut slot.sub_event_items) {
        let Some(prior) = index.get(item.id.as_deref().unwrap_or_default().trim()) else {
            continue;
        };
        item.members_accepted = prior.members_accepted;
        item.members_pending = prior.members_pending;
        item.cars_pending = prior.cars_pending;
        item.accommodation_pending = prior.accommodation_pending;
        item.supplies_pending = prior.supplies_pending;
        item.cars_accepted = prior.cars_accepted;
        item.accommodation_accepted = prior.accommodation_accepted;
        item.supplies_accepted = prior.supplies_accepted;
        item.cars_capacity_min = prior.cars_capacity_min;
        item.cars_capacity_max = prior.cars_capacity_max;
        item.accommodation_capacity_min = prior.accommodation_capacity_min;
        item.accommodation_capacity_max = prior.accommodation_capacity_max;
        item.supplies_capacity_min = prior.supplies_capacity_min;
        item.supplies_capacity_max = prior.supplies_capacity_max;
        item.groups_pending = prior.groups_pending;
    }
}

use crate::domain::events::document::activity_event::tournament_current_stage;
use mongodb::bson::{self, Bson, Document, doc};
use myscoutee_base::{
    common::{distinct_ids, first_non_blank},
    domain::accounts::{count, profile_strings},
};
pub type SlotStates = HashMap<(String, String), Document>;
pub fn slot_owner(slot: &EventSubEventsSlot) -> &str {
    first_non_blank([
        slot.slot_source_id.as_deref().unwrap_or_default(),
        &slot.parent_event_id,
        &slot.id,
    ])
    .unwrap_or_default()
}

fn slot_metric(
    record: Option<&Document>,
    kind: &str,
    a: &mut Option<i32>,
    p: &mut Option<i32>,
    lo: &mut Option<i32>,
    hi: &mut Option<i32>,
) {
    let values = if let Some(row) = record {
        if let Ok(metric) = row
            .get_document("resourceMetricsByType")
            .and_then(|r| r.get_document(kind))
        {
            [
                count(metric, "accepted") as i32,
                count(metric, "pending") as i32,
                count(metric, "capacityMin") as i32,
                count(metric, "capacityMax") as i32,
            ]
        } else {
            let settings = row
                .get_document("assetSettingsByType")
                .and_then(|r| r.get_document(kind))
                .ok();
            let mut ids = row
                .get_document("assetAssignmentIds")
                .map(|r| profile_strings(r, kind))
                .unwrap_or_default();
            if ids.is_empty()
                && let Some(s) = settings
            {
                ids.extend(s.keys().cloned())
            }
            let mut values = [0; 4];
            for id in distinct_ids(ids.iter().map(String::as_str)) {
                if let Some(cfg) = settings.and_then(|s| s.get_document(&id).ok()) {
                    values[2] += count(cfg, "capacityMin") as i32;
                    values[3] += count(cfg, "capacityMax") as i32;
                }
                if kind == "Supplies" {
                    if let Ok(entries) = row
                        .get_document("supplyContributionEntriesByAssetId")
                        .and_then(|r| r.get_array(&id))
                    {
                        for entry in entries.iter().filter_map(Bson::as_document) {
                            values[0] += count(entry, "quantity") as i32
                        }
                    }
                } else {
                    values[0] += 1
                }
            }
            values
        }
    } else {
        [*a, *p, *lo, *hi].map(|n| n.unwrap_or_default().max(0))
    };
    [*a, *p, *lo, *hi] = values.map(Some);
}
pub fn apply_slot_states(
    slots: &mut [EventSubEventsSlot],
    resources: &SlotStates,
    states: &SlotStates,
) -> mongodb::error::Result<()> {
    for slot in slots {
        let owner = slot_owner(slot).to_owned();
        let mut stages = Vec::new();
        for item in &mut slot.sub_event_items {
            let key = (owner.clone(), item.id.clone().unwrap_or_default());
            if item.runtime_kind.as_deref() == Some("MAIN_EVENT") {
                let record = resources.get(&key);
                slot_metric(
                    record,
                    "Transport",
                    &mut item.cars_accepted,
                    &mut item.cars_pending,
                    &mut item.cars_capacity_min,
                    &mut item.cars_capacity_max,
                );
                slot_metric(
                    record,
                    "Accommodation",
                    &mut item.accommodation_accepted,
                    &mut item.accommodation_pending,
                    &mut item.accommodation_capacity_min,
                    &mut item.accommodation_capacity_max,
                );
                slot_metric(
                    record,
                    "Supplies",
                    &mut item.supplies_accepted,
                    &mut item.supplies_pending,
                    &mut item.supplies_capacity_min,
                    &mut item.supplies_capacity_max,
                );
            }
            if let Some(state) = states.get(&key) {
                for (k, v) in [
                    ("stageStatus", &mut item.stage_status),
                    ("stageStatusReason", &mut item.stage_status_reason),
                    ("stageStatusUpdatedAt", &mut item.stage_status_updated_at),
                    ("stageFinalizedAt", &mut item.stage_finalized_at),
                    (
                        "stageFinalizedByUserId",
                        &mut item.stage_finalized_by_user_id,
                    ),
                ] {
                    *v = Some(
                        first_non_blank([
                            state.get_str(k).unwrap_or_default(),
                            v.as_deref().unwrap_or_default(),
                        ])
                        .unwrap_or_default()
                        .to_owned(),
                    );
                }
                for (k, v) in [
                    ("groupsCount", &mut item.groups_count),
                    ("stageResultRevision", &mut item.stage_result_revision),
                ] {
                    if !matches!(state.get(k), None | Some(Bson::Null)) {
                        *v = Some(count(state, k) as i32)
                    }
                }
                item.groups_pending = Some(item.groups_pending.unwrap_or_default().max(0));
            }
            stages.push(Bson::Document(doc!{"id":item.id.as_deref(),"name":item.name.as_deref(),"optional":item.optional,"stageStatus":item.stage_status.as_deref(),"tournamentGroupCapacityMin":item.tournament_group_capacity_min,"tournamentGroupCapacityMax":item.tournament_group_capacity_max,"tournamentLeaderboardType":item.tournament_leaderboard_type.as_deref()}));
        }
        slot.current_stage = tournament_current_stage(&stages)
            .map(bson::from_document)
            .transpose()?;
    }
    Ok(())
}

// Commands and scheduling reuse the list timeline without materializing definitions.
pub fn runtime_stages(row: &Document) -> mongodb::error::Result<Vec<Bson>> {
    if let Ok(stages) = row.get_array("subEvents")
        && !stages.is_empty()
    {
        return Ok(stages.clone());
    }
    let Ok(definitions) = row.get_array("subEventDefinitions") else {
        return Ok(vec![]);
    };
    if row.get_bool("subEventsEnabled") == Ok(false) || definitions.is_empty() {
        return Ok(vec![]);
    }
    let definitions = definitions
        .iter()
        .filter_map(Bson::as_document)
        .map(|d| bson::from_document(d.clone()))
        .collect::<Result<Vec<_>, _>>()?;
    let (entries, _) = stage_timeline(definitions, count(row, "capacityMax") as i32);
    let start = row.get_str("startAtIso").ok().and_then(slot_date);
    stage_records(&stage_items(&entries, start))
}
pub fn stage_records(items: &[SubEventItem]) -> mongodb::error::Result<Vec<Bson>> {
    items
        .iter()
        .map(|item| {
            let mut stage = bson::to_document(item)?;
            for key in ["runtimeKind", "eventId", "groupsCount"] {
                stage.remove(key);
            }
            Ok(Bson::Document(stage))
        })
        .collect()
}
