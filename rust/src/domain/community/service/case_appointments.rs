use super::{
    case_participants::participation,
    community_case_counter_work::text,
    community_case_items::documents,
    community_cases::{case_page, visible},
};
use crate::domain::{
    community::{
        document::service_provider_calendar::{Appointment, Calendar},
        dto::service_offering::ServiceOffering,
    },
    events::{
        dto::events_dtos::{CheckoutSlot, CheckoutSlotDay},
        mapper::activity_event_sub_events::{slot_anchor_date, slot_occurrence_starts},
    },
    groups::api::base_groups::BASE_IDS,
    payments::api::service_slot_pricing::{PricingSnapshot, quote_service_slot},
};
use axum::http::StatusCode;
use mongodb::{
    Database,
    bson::{Document, doc},
};
use myscoutee_base::common::{iso, mongo_id, parse_exact_instant};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use time::{Duration, OffsetDateTime};

const CALENDARS: &str = "serviceProviderCalendars";
const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;
const BAD: StatusCode = StatusCode::BAD_REQUEST;
const DENIED: StatusCode = StatusCode::FORBIDDEN;
type Response<T> = Result<T, StatusCode>;

async fn provider_calendar(db: &Database, provider: &str) -> Response<Calendar> {
    Ok(db
        .collection::<Calendar>(CALENDARS)
        .find_one(doc! {"_id":mongo_id::value(provider)})
        .await
        .map_err(|_| STORAGE)?
        .unwrap_or_default())
}
struct Context<'a> {
    row: Document,
    service: ServiceOffering,
    calendar: Calendar,
    actor: &'a str,
    case_id: &'a str,
    service_id: &'a str,
    provider: &'a str,
    bookable: bool,
}
async fn context<'a>(
    db: &Database,
    actor: &'a str,
    case_id: &'a str,
    service_id: &'a str,
    provider: &'a str,
) -> Response<Context<'a>> {
    let row = visible(db, actor, case_id).await?;
    let service = db
        .collection::<ServiceOffering>("serviceOfferings")
        .find_one(doc! {"_id":mongo_id::value(service_id)})
        .await
        .map_err(|_| STORAGE)?
        .ok_or(StatusCode::NOT_FOUND)?;
    if service.base_group_id != BASE_IDS[1] || !participation(&row, actor).0 {
        return Err(DENIED);
    }
    let mut linked = false;
    let mut accepted = false;
    for v in documents(&row, "support") {
        if text(v, "accountId") == provider && text(v, "serviceId") == service_id {
            linked = true;
            accepted |= text(v, "status") == "accepted";
        }
    }
    if !linked {
        return Err(DENIED);
    }
    let calendar = provider_calendar(db, provider).await?;
    let bookable = accepted
        && matches!(text(&row, "status"), "open" | "in-progress")
        && service.status == "published"
        && service.slots_enabled
        && service
            .staff_account_ids
            .iter()
            .flatten()
            .any(|a| a == provider);
    Ok(Context {
        row,
        service,
        calendar,
        actor,
        case_id,
        service_id,
        provider,
        bookable,
    })
}
struct Occurrence {
    id: String,
    template: String,
    start: OffsetDateTime,
    end: OffsetDateTime,
}
fn overlaps(a: &Appointment, start: OffsetDateTime, end: OffsetDateTime) -> bool {
    parse_exact_instant(&a.start_at_iso).is_some_and(|s| s < end)
        && parse_exact_instant(&a.end_at_iso).is_some_and(|e| e > start)
}
fn parse_day(day: &str) -> Response<OffsetDateTime> {
    if day.len() != 10 {
        return Err(BAD);
    }
    parse_exact_instant(&format!("{day}T00:00:00Z")).ok_or(BAD)
}
fn date_range(
    start: Option<&str>,
    end: Option<&str>,
    now: OffsetDateTime,
) -> Response<(OffsetDateTime, OffsetDateTime)> {
    let from = start
        .map(parse_day)
        .transpose()?
        .unwrap_or_else(|| now.date().midnight().assume_utc());
    let to = match end {
        Some(d) => parse_day(d)?,
        None => from.checked_add(Duration::days(31)).ok_or(BAD)?,
    };
    if to < from || to - from > Duration::days(92) {
        return Err(BAD);
    }
    Ok((from, to.checked_add(Duration::DAY).ok_or(BAD)?))
}
impl Context<'_> {
    fn owns(&self, a: &Appointment) -> bool {
        a.customer_account_id == self.actor
            && a.case_id == self.case_id
            && a.service_id == self.service_id
    }
    fn bookings(&self) -> Vec<&Appointment> {
        self.calendar
            .appointments
            .iter()
            .filter(|a| self.owns(a) && a.status == "booked")
            .collect()
    }
    fn occurrences(&self, from: OffsetDateTime, to: OffsetDateTime) -> Vec<Occurrence> {
        let mut rows = Vec::new();
        let s = &self.service;
        let (Some(first), Some(last)) = (
            s.start_at_iso.as_deref().and_then(parse_exact_instant),
            s.end_at_iso.as_deref().and_then(parse_exact_instant),
        ) else {
            return rows;
        };
        let templates = s.slot_templates.as_deref().unwrap_or_default();
        let overrides = templates
            .iter()
            .filter_map(|t| {
                t.override_date
                    .as_deref()?
                    .get(..10)
                    .and_then(|d| parse_day(d).ok())
                    .map(|v| v.date())
            })
            .collect::<HashSet<_>>();
        for t in templates {
            if t.closed == Some(true) {
                continue;
            }
            let (Some(id), Some(template)) =
                (&t.id, t.start_at.as_deref().and_then(parse_exact_instant))
            else {
                continue;
            };
            let special = t
                .override_date
                .as_ref()
                .is_some_and(|d| !d.trim().is_empty());
            let freq = if special { "One-time" } else { &s.frequency };
            for start in slot_occurrence_starts(freq, template, from, to) {
                if !special && overrides.contains(&slot_anchor_date(start, template, first)) {
                    continue;
                }
                let Some(end) = start.checked_add(Duration::minutes(s.duration_minutes.into()))
                else {
                    continue;
                };
                if start < first || end > last {
                    continue;
                }
                rows.push(Occurrence {
                    id: format!("{}:slot:{id}:{}", self.service_id, iso(start)),
                    template: id.clone(),
                    start,
                    end,
                });
            }
        }
        rows.sort_by(|a, b| {
            a.start
                .cmp(&b.start)
                .then_with(|| a.id.encode_utf16().cmp(b.id.encode_utf16()))
        });
        rows
    }
    fn slot(
        &self,
        o: Occurrence,
        occupied: i32,
        available: i32,
        mine: bool,
        quote: PricingSnapshot,
    ) -> CheckoutSlot {
        let start = iso(o.start);
        let end = iso(o.end);
        CheckoutSlot {
            id: o.id.clone(),
            parent_event_id: self.case_id.to_owned(),
            slot_source_id: o.id,
            slot_template_id: o.template,
            title: self.service.title.clone(),
            timeframe: format!("{start} – {end}"),
            start_at_iso: start,
            end_at_iso: end,
            capacity_total: 1,
            accepted_members: occupied,
            pending_members: 0,
            available_slots: available,
            booked_by_viewer: mine,
            amount: quote.amount,
            currency: quote.currency,
            pricing_summary_rows: quote.rows,
        }
    }
    fn quote_slot(&self, o: Occurrence, now: OffsetDateTime) -> CheckoutSlot {
        let mut occupied = 0;
        let mut mine = false;
        for a in &self.calendar.appointments {
            if a.status == "booked" && overlaps(a, o.start, o.end) {
                occupied = 1;
                mine |= self.owns(a) && a.slot_id == o.id;
            }
        }
        let available = i32::from(occupied == 0 && o.start > now);
        let quote = quote_service_slot(
            self.service.pricing.as_ref(),
            &o.template,
            &iso(o.start),
            occupied,
            now,
        );
        self.slot(o, occupied, available, mine, quote)
    }
}
fn days(rows: &[CheckoutSlot], currency: &Option<String>) -> Vec<CheckoutSlotDay> {
    let mut days = Vec::new();
    let mut index = HashMap::new();
    for s in rows {
        let key = &s.start_at_iso[..10];
        let i = *index.entry(key).or_insert_with(|| {
            let i = days.len();
            days.push(CheckoutSlotDay {
                date_key: key.to_owned(),
                slot_count: 0,
                available_slots: 0,
                booked_by_viewer: false,
                lowest_amount: s.amount,
                currency: currency.clone(),
            });
            i
        });
        let d = &mut days[i];
        d.slot_count += 1;
        d.available_slots += i32::from(s.available_slots > 0);
        d.booked_by_viewer |= s.booked_by_viewer;
        d.lowest_amount = d.lowest_amount.min(s.amount);
    }
    days
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Query {
    #[serde(rename = "userId")]
    _user_id: String,
    service_id: String,
    provider_account_id: String,
    view: Option<String>,
    cursor: Option<String>,
    range_start: Option<String>,
    range_end: Option<String>,
    limit: Option<String>,
}
pub async fn slots(db: &Database, actor: &str, case_id: &str, q: Query) -> Response<Value> {
    let c = context(db, actor, case_id, &q.service_id, &q.provider_account_id).await?;
    let now = OffsetDateTime::now_utc();
    let (from, until) = date_range(q.range_start.as_deref(), q.range_end.as_deref(), now)?;
    let (offset, _) = case_page(q.cursor.as_deref(), None)?;
    let limit = q
        .limit
        .filter(|s| !s.is_empty())
        .map(|s| s.parse::<i32>())
        .transpose()
        .map_err(|_| BAD)?
        .unwrap_or(20)
        .clamp(1, 100) as usize;
    let own = c.bookings();
    let rows = if q.view.as_deref() == Some("basket") || !c.bookable {
        own.iter()
            .filter_map(|a| {
                let start = parse_exact_instant(&a.start_at_iso)?;
                if start <= now {
                    return None;
                }
                let o = Occurrence {
                    id: a.slot_id.clone(),
                    template: a.slot_template_id.clone(),
                    start,
                    end: parse_exact_instant(&a.end_at_iso)?,
                };
                Some(c.slot(
                    o,
                    1,
                    0,
                    true,
                    PricingSnapshot {
                        amount: a.amount,
                        currency: a.currency.clone(),
                        rows: a.pricing_summary_rows.clone(),
                    },
                ))
            })
            .collect::<Vec<_>>()
    } else {
        c.occurrences(from, until - Duration::SECOND)
            .into_iter()
            .map(|o| c.quote_slot(o, now))
            .collect()
    };
    let currency = c
        .service
        .pricing
        .as_ref()
        .map_or_else(|| Some("USD".to_owned()), |p| p.currency.clone());
    let begin = rows.len().min(offset as usize);
    let end = rows.len().min(begin + limit);
    let next = (end < rows.len()).then(|| end.to_string());
    Ok(
        json!({"result":{"eventId":case_id,"mode":"service","days":days(&rows,&currency),"slots":&rows[begin..end],"total":rows.len(),"nextCursor":next,"currency":currency,"optionalSubEvents":[],"checkoutBasket":null},"version":c.calendar.version,"appointments":own,"service":c.service}),
    )
}

use super::community_case_save::Change;
use mongodb::{
    bson,
    error::{ErrorKind, WriteFailure},
};
use myscoutee_base::domain::accounts::profile_strings;
use uuid::Uuid;
const CONFLICT: StatusCode = StatusCode::CONFLICT;

async fn persist(db: &Database, provider: &str, cal: &mut Calendar) -> Response<()> {
    let old = cal.version;
    cal.version = Some(old.map_or(0, |v| v + 1));
    let mut record = bson::to_document(cal).map_err(|_| STORAGE)?;
    record.insert("_id", mongo_id::value(provider));
    // Spring maps nested appointment IDs to _id in Mongo and id in JSON.
    for value in record.get_array_mut("appointments").map_err(|_| STORAGE)? {
        let row = value.as_document_mut().ok_or(STORAGE)?;
        let id = row.remove("id").ok_or(STORAGE)?;
        row.insert("_id", id);
    }
    let col = db.collection::<Document>(CALENDARS);
    if let Some(version) = old {
        let result = col
            .replace_one(
                doc! {"_id":mongo_id::value(provider),"version":version},
                record,
            )
            .await
            .map_err(|_| STORAGE)?;
        if result.matched_count != 1 {
            return Err(CONFLICT);
        }
    } else if let Err(e) = col.insert_one(record).await {
        return Err(match e.kind.as_ref() {
            ErrorKind::Write(WriteFailure::WriteError(e)) if e.code == 11000 => CONFLICT,
            ErrorKind::Command(e) if e.code == 11000 => CONFLICT,
            _ => STORAGE,
        });
    }
    Ok(())
}

fn changed(record: Document) -> Change {
    Change {
        record,
        action: "appointments-updated".into(),
    }
}

pub async fn cancel(
    db: &Database,
    actor: &str,
    case_id: &str,
    provider: &str,
    id: &str,
) -> Response<Change> {
    let row = visible(db, actor, case_id).await?;
    let mut calendar = provider_calendar(db, provider).await?;
    let a = calendar
        .appointments
        .iter_mut()
        .find(|a| a.id == id && a.case_id == case_id)
        .ok_or(StatusCode::NOT_FOUND)?;
    if actor != provider && actor != a.customer_account_id && text(&row, "ownerAccountId") != actor
    {
        return Err(DENIED);
    }
    if a.status != "cancelled" {
        a.status = "cancelled".to_owned();
        a.updated_at_iso = iso(OffsetDateTime::now_utc());
        calendar.last_operation_id = None;
        calendar.last_operation_signature = None;
        persist(db, provider, &mut calendar).await?;
    }
    Ok(changed(row))
}

impl Context<'_> {
    fn new_appointment(&self, id: &str, now: OffsetDateTime) -> Response<Appointment> {
        if !self.bookable {
            return Err(CONFLICT);
        }
        if !id.starts_with(&format!("{}:slot:", self.service_id)) || !id.ends_with('Z') {
            return Err(BAD);
        }
        // The client timestamp only narrows the lookup to a day of the stored schedule.
        let at = id
            .match_indices(':')
            .filter_map(|(i, _)| id.get(i + 1..))
            .find(|v| {
                v.as_bytes().get(10) == Some(&b'T')
                    && v.as_bytes().get(4) == Some(&b'-')
                    && v.as_bytes().get(7) == Some(&b'-')
            })
            .and_then(parse_exact_instant)
            .ok_or(BAD)?;
        let day = at.date().midnight().assume_utc();
        let o = self
            .occurrences(day, day + Duration::seconds(86399))
            .into_iter()
            .find(|s| s.id == id)
            .ok_or(CONFLICT)?;
        if o.start <= now
            || self
                .calendar
                .appointments
                .iter()
                .any(|a| a.status == "booked" && !self.owns(a) && overlaps(a, o.start, o.end))
        {
            return Err(CONFLICT);
        }
        let start = iso(o.start);
        let quote = quote_service_slot(self.service.pricing.as_ref(), &o.template, &start, 0, now);
        Ok(Appointment {
            id: Uuid::new_v4().to_string(),
            case_id: self.case_id.into(),
            service_id: self.service_id.into(),
            provider_account_id: self.provider.into(),
            customer_account_id: self.actor.into(),
            slot_id: o.id,
            slot_template_id: o.template,
            start_at_iso: start,
            end_at_iso: iso(o.end),
            status: "booked".into(),
            amount: quote.amount,
            currency: quote.currency,
            pricing_summary_rows: quote.rows,
            created_at_iso: iso(now),
            updated_at_iso: iso(now),
        })
    }
    fn select_slots(&mut self, ids: &[String], now: OffsetDateTime) -> Response<()> {
        let mut previous = HashMap::new();
        for i in 0..self.calendar.appointments.len() {
            let a = &self.calendar.appointments[i];
            if !self.owns(a)
                || a.status != "booked"
                || !parse_exact_instant(&a.start_at_iso).is_some_and(|s| s > now)
            {
                continue;
            }
            if ids.contains(&a.slot_id) {
                previous.insert(a.slot_id.clone(), i);
            } else {
                let a = &mut self.calendar.appointments[i];
                a.status = "cancelled".into();
                a.updated_at_iso = iso(now);
            }
        }
        let mut selected = Vec::<usize>::new();
        for id in ids {
            let i = if let Some(&i) = previous.get(id) {
                i
            } else {
                let a = self.new_appointment(id, now)?;
                self.calendar.appointments.push(a);
                self.calendar.appointments.len() - 1
            };
            let a = &self.calendar.appointments[i];
            let start = parse_exact_instant(&a.start_at_iso).ok_or(STORAGE)?;
            let end = parse_exact_instant(&a.end_at_iso).ok_or(STORAGE)?;
            if selected
                .iter()
                .any(|j| overlaps(&self.calendar.appointments[*j], start, end))
            {
                return Err(CONFLICT);
            }
            selected.push(i);
        }
        Ok(())
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Selection {
    service_id: String,
    provider_account_id: String,
    slot_ids: Vec<String>,
    version: Option<i64>,
    pub operation_id: String,
}
pub async fn save(
    db: &Database,
    actor: &str,
    case_id: &str,
    q: &Selection,
) -> Response<(Value, Change)> {
    if q.operation_id.trim().is_empty()
        || q.operation_id.encode_utf16().count() > 100
        || q.slot_ids.len() > 50
    {
        return Err(BAD);
    }
    let mut c = context(db, actor, case_id, &q.service_id, &q.provider_account_id).await?;
    if text(&c.row, "ownerAccountId") != actor
        && !profile_strings(&c.row, "audienceAccountIds")
            .iter()
            .any(|id| id == actor)
    {
        return Err(DENIED);
    }
    let mut ids = q.slot_ids.clone();
    ids.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    ids.dedup();
    let signature = format!("{actor}:{case_id}:{}:{}", q.service_id, ids.join("|"));
    if c.calendar.last_operation_id.as_ref() == Some(&q.operation_id) {
        if c.calendar.last_operation_signature.as_ref() != Some(&signature) {
            return Err(CONFLICT);
        }
    } else {
        if c.calendar.version != q.version {
            return Err(CONFLICT);
        }
        c.select_slots(&ids, OffsetDateTime::now_utc())?;
        c.calendar.last_operation_id = Some(q.operation_id.clone());
        c.calendar.last_operation_signature = Some(signature);
        persist(db, c.provider, &mut c.calendar).await?;
    }
    let result = json!({"version":c.calendar.version,"appointments":c.bookings()});
    Ok((result, changed(c.row)))
}

use super::{
    community_access::document_id, community_case_counter_work::CASES, community_case_items::tasks,
};
use futures_util::TryStreamExt;
use mongodb::bson::Bson;

async fn calendar_records(
    db: &Database,
    col: &str,
    key: &str,
    ids: HashSet<&str>,
    projection: Document,
) -> Response<HashMap<String, Document>> {
    let mut out = HashMap::new();
    if ids.is_empty() {
        return Ok(out);
    }
    let values = ids
        .into_iter()
        .map(|id| {
            if key == "_id" {
                mongo_id::value(id)
            } else {
                Bson::from(id)
            }
        })
        .collect::<Vec<_>>();
    let mut cursor = db
        .collection::<Document>(col)
        .find(doc! {key:{"$in":values}})
        .projection(projection)
        .await
        .map_err(|_| STORAGE)?;
    while let Some(row) = cursor.try_next().await.map_err(|_| STORAGE)? {
        let id = if key == "_id" {
            document_id(&row)
        } else {
            text(&row, key).to_owned()
        };
        out.insert(id, row);
    }
    Ok(out)
}

pub async fn agenda(db: &Database, actor: &str, start: &str, end: &str) -> Response<Value> {
    let (from, to) = date_range(Some(start), Some(end), OffsetDateTime::now_utc())?;
    let cal = provider_calendar(db, actor).await?;
    let appointments = cal
        .appointments
        .iter()
        .filter(|a| a.status == "booked" && overlaps(a, from, to))
        .collect::<Vec<_>>();
    let mut fields = doc! {"title":1,"caseType":1,"status":1,"baseGroupId":1,"participantAccountIds":1,"support":1,"memberStates":1};
    let cases = calendar_records(
        db,
        CASES,
        "_id",
        appointments.iter().map(|a| a.case_id.as_str()).collect(),
        fields.clone(),
    )
    .await?;
    let services = calendar_records(
        db,
        "serviceOfferings",
        "_id",
        appointments.iter().map(|a| a.service_id.as_str()).collect(),
        doc! {"title":1},
    )
    .await?;
    let people = calendar_records(
        db,
        "users",
        "userId",
        appointments
            .iter()
            .map(|a| a.customer_account_id.as_str())
            .collect(),
        doc! {"userId":1,"name":1},
    )
    .await?;
    let mut entries = Vec::new();
    for a in appointments {
        let Some(row) = cases.get(&a.case_id) else {
            continue;
        };
        if !participation(row, actor).0 {
            continue;
        }
        let title = services.get(&a.service_id).map_or("", |s| text(s, "title"));
        let name = people
            .get(&a.customer_account_id)
            .map_or("", |p| text(p, "name"));
        entries.push((a.start_at_iso.clone(),json!({"appointment":a,"caseTitle":text(row,"title"),"serviceTitle":title,"customerName":name,"caseId":a.case_id,"task":null,"caseType":text(row,"caseType"),"caseStatus":text(row,"status")})));
    }
    let lo = iso(from);
    let task_filter = doc! {"assigneeAccountIds":actor,"startAtIso":{"$lt":iso(to)},"$or":[{"endAtIso":{"$gt":&lo}},{"endAtIso":null,"startAtIso":{"$gte":&lo}}]};
    let filter = doc! {"baseGroupId":BASE_IDS[1],"participantAccountIds":actor,"status":{"$nin":["cancelled","trash"]},"boardTasks":{"$elemMatch":task_filter}};
    fields.insert("boardTasks", 1);
    let mut assigned = db
        .collection::<Document>(CASES)
        .find(filter)
        .projection(fields)
        .await
        .map_err(|_| STORAGE)?;
    while let Some(row) = assigned.try_next().await.map_err(|_| STORAGE)? {
        if !participation(&row, actor).0 {
            continue;
        }
        let Value::Array(items) = tasks(&row) else {
            continue;
        };
        for task in items {
            if task["status"] == "deleted"
                || !task["assigneeAccountIds"]
                    .as_array()
                    .is_some_and(|ids| ids.iter().any(|id| id == actor))
            {
                continue;
            }
            let Some(at) = task["startAtIso"].as_str() else {
                continue;
            };
            let Some(first) = parse_exact_instant(at) else {
                continue;
            };
            let last = task["endAtIso"]
                .as_str()
                .and_then(parse_exact_instant)
                .unwrap_or(first);
            if first >= to || first < from && last <= from {
                continue;
            }
            entries.push((at.to_owned(),json!({"appointment":null,"caseTitle":text(&row,"title"),"serviceTitle":task["title"],"customerName":"","caseId":document_id(&row),"task":task,"caseType":text(&row,"caseType"),"caseStatus":text(&row,"status")})));
        }
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(Value::Array(
        entries.into_iter().map(|(_, item)| item).collect(),
    ))
}
