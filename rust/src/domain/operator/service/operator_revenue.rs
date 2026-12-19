use crate::domain::{
    payments::service::payment_revenue::{Payment, candidates},
    registry::registry_revenue as protocol,
};
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
};
use myscoutee_base::{
    common::{bootstrap::Error, iso, parse_exact_instant},
    domain::chat::mapper::chat::text,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use time::{Date, Duration, OffsetDateTime};

// BigDecimal.valueOf(amount).setScale(digits, HALF_EVEN), using the shortest
// decimal representation to avoid rounding an already scaled binary float.
fn minor(amount: f64, digits: usize) -> Option<i64> {
    if !amount.is_finite() || amount < 0.0 || amount > protocol::MAX_MINOR as f64 {
        return None;
    }
    if amount == 0.0 {
        return Some(0);
    }
    let decimal = amount.to_string();
    let (whole, frac) = decimal.split_once('.').unwrap_or((&decimal, ""));
    let mut units = whole.parse::<i64>().ok()?;
    let mut rest = frac.bytes();
    for _ in 0..digits {
        units = units
            .checked_mul(10)?
            .checked_add(i64::from(rest.next().unwrap_or(b'0') - b'0'))?;
    }
    let digit = rest.next().unwrap_or(b'0');
    if digit > b'5' || digit == b'5' && (units % 2 == 1 || rest.any(|c| c != b'0')) {
        units = units.checked_add(1)?;
    }
    (units <= protocol::MAX_MINOR).then_some(units)
}

#[derive(Default)]
pub(super) struct Point {
    events: i64,
    assets: i64,
    event_amount: i64,
    asset_amount: i64,
    pub captured: i64,
    pub refunded: i64,
    pub count: i64,
    users: HashSet<String>,
}
impl Point {
    fn add(&mut self, captured: i64, refunded: i64, user: &str) -> bool {
        if self.captured > protocol::MAX_MINOR - captured
            || self.refunded > protocol::MAX_MINOR - refunded
            || self.count >= protocol::MAX_PAYMENT_COUNT
        {
            return false;
        }
        self.captured += captured;
        self.refunded += refunded;
        self.count += 1;
        if !user.is_empty() {
            self.users.insert(user.to_owned());
        }
        true
    }
    fn dto(&self) -> Value {
        let net = self.captured - self.refunded;
        json!({"payableEvents":self.events,"payableAssets":self.assets,"projectedEventMinor":self.event_amount,"projectedAssetMinor":self.asset_amount,
 "capturedPaymentMinor":self.captured,"refundedPaymentMinor":self.refunded,"netPaymentMinor":net,"commissionBasisMinor":net,"estimatedCommissionMinor":protocol::commission(net),"paymentCount":self.count,"payingUsers":self.users.len()})
    }
}

fn payment_amounts(row: &Payment) -> Option<(String, i64, i64)> {
    let code = row.currency.as_deref()?.trim().to_ascii_uppercase();
    let digits = protocol::digits(&code)?;
    let captured = minor(row.amount?, digits).filter(|v| *v > 0)?;
    if row.status == "approved" {
        return (row.refunded_amount.unwrap_or_default() == 0.0).then_some((code, captured, 0));
    }
    if !row
        .refund_currency
        .as_deref()?
        .trim()
        .eq_ignore_ascii_case(&code)
    {
        return None;
    }
    let refunded = minor(row.refunded_amount?, digits)?;
    (refunded > 0 && refunded <= captured).then_some((code, captured, refunded))
}
fn payment_day(row: &Payment) -> Option<Date> {
    Some(parse_exact_instant(row.created_date.as_deref()?.trim())?.date())
}

pub(super) type DailyAmounts = BTreeMap<String, Point>;
// Revisions (including refunds) belong to the day of the original payment.
pub(super) async fn daily_history(
    db: &Database,
    before: Date,
) -> Result<BTreeMap<Date, DailyAmounts>, Error> {
    let mut days = BTreeMap::<Date, DailyAmounts>::new();
    let mut rows = candidates(db, true).await?;
    while let Some(row) = rows.try_next().await? {
        if row.simulated() {
            continue;
        }
        let Some(day) = payment_day(&row).filter(|d| *d < before) else {
            continue;
        };
        let amounts = days.entry(day).or_default();
        if let Some((code, captured, refunded)) = payment_amounts(&row) {
            amounts.entry(code).or_default().add(captured, refunded, "");
        }
    }
    Ok(days)
}

#[derive(Default)]
struct Category {
    count: i64,
    projected: i64,
}
impl Category {
    fn dto(&self, label: &str) -> Value {
        let key = label
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("-")
            .to_ascii_lowercase();
        let key = if key.is_empty() { "asset" } else { &key };
        let (icon, tone) = match key {
            "accommodation" => ("hotel", "gold"),
            "transport" => ("directions_car", "blue"),
            "supplies" => ("inventory_2", "green"),
            _ => ("category", "slate"),
        };
        let known = icon != "category";
        json!({"key":key,"labelKey":known.then(||format!("operator.revenue.category.{key}")),"label":(!known).then_some(label),"icon":icon,"tone":tone,"payableAssets":self.count,"projectedMinor":self.projected})
    }
}

#[derive(Default)]
struct Currency {
    total: Point,
    buyers: HashSet<String>,
    borrowers: HashSet<String>,
    categories: HashMap<String, Category>,
    timeline: HashMap<Date, Point>,
}
impl Currency {
    fn dto(&self, code: &str, today: Date) -> Value {
        let mut value = self.total.dto();
        value["currencyCode"] = json!(code);
        value["fractionDigits"] = json!(protocol::digits(code));
        value["eventBuyers"] = json!(self.buyers.len());
        value["assetBorrowers"] = json!(self.borrowers.len());
        let mut categories = self.categories.iter().collect::<Vec<_>>();
        categories.sort_by(|(a, left), (b, right)| {
            right.projected.cmp(&left.projected).then_with(|| a.cmp(b))
        });
        value["assetCategories"] = Value::Array(
            categories
                .into_iter()
                .map(|(key, category)| category.dto(key))
                .collect(),
        );
        let empty = Point::default();
        value["timeline"] = Value::Array(
            (0..14)
                .rev()
                .map(|i| {
                    let date = today - Duration::days(i);
                    let mut point = self.timeline.get(&date).unwrap_or(&empty).dto();
                    point["dateKey"] = json!(date.to_string());
                    point["label"] = json!(date.to_string());
                    point
                })
                .collect(),
        );
        value
    }
}

fn amount(d: &Document, key: &str) -> Option<f64> {
    match d.get(key)? {
        Bson::Double(n) => Some(*n),
        Bson::Int32(n) => Some(f64::from(*n)),
        Bson::Int64(n) => Some(*n as f64),
        _ => None,
    }
}
fn docs<'a>(d: &'a Document, key: &str) -> impl Iterator<Item = &'a Document> {
    d.get_array(key)
        .ok()
        .into_iter()
        .flatten()
        .filter_map(Bson::as_document)
}

fn add_unit(units: &mut HashMap<String, i64>, parent: &Document) {
    let Ok(pricing) = parent.get_document("pricing") else {
        return;
    };
    if pricing.get_bool("enabled") == Ok(false) {
        return;
    }
    let code = text(pricing, "currency").to_ascii_uppercase();
    let Some(digits) = protocol::digits(&code) else {
        return;
    };
    let Some(mut unit) = amount(pricing, "basePrice").and_then(|v| minor(v, digits)) else {
        return;
    };
    if pricing.get_bool("slotPricingEnabled").unwrap_or(false) {
        for price in docs(pricing, "slotOverrides")
            .filter_map(|s| amount(s, "price").and_then(|v| minor(v, digits)))
        {
            unit = unit.max(price);
        }
    }
    if unit > 0 {
        let total = units.entry(code).or_default();
        if let Some(next) = total.checked_add(unit) {
            *total = next;
        }
    }
}
fn first<'a>(row: &'a Document, a: &str, b: &str) -> &'a str {
    let s = text(row, a);
    if s.is_empty() { text(row, b) } else { s }
}
fn asset_category(row: &Document) -> &str {
    let label = first(row, "type", "category");
    match label.to_ascii_lowercase().as_str() {
        "transport" | "vehicle" => "Transport",
        "accommodation" | "lodging" | "property" => "Accommodation",
        "supplies" | "supply" | "equipment" | "gear" => "Supplies",
        "" => "Asset",
        _ => label,
    }
}

#[derive(Default)]
struct Summary {
    events: HashSet<String>,
    assets: HashSet<String>,
    currencies: BTreeMap<String, Currency>,
}
impl Summary {
    fn product(&mut self, d: &Document, asset: bool, today: Date) {
        let id = text(d, if asset { "assetId" } else { "sourceId" });
        if id.is_empty() {
            return;
        }
        if asset {
            self.assets.insert(id.to_owned());
        } else {
            self.events.insert(id.to_owned());
        }
        let mut units = HashMap::new();
        add_unit(&mut units, d);
        if !asset {
            for sub in docs(d, "subEvents").filter(|s| s.get_bool("optional").unwrap_or(false)) {
                add_unit(&mut units, sub);
            }
        }
        if units.is_empty() {
            return;
        }
        let count = (amount(d, if asset { "quantity" } else { "capacityTotal" }).unwrap_or(1.0)
            as i64)
            .max(1);
        let day = parse_exact_instant(first(d, "createdDate", "updatedDate"))
            .map(|v| v.date())
            .filter(|v| in_timeline(*v, today));
        for (code, unit) in units {
            let Some(projected) = unit.checked_mul(count) else {
                continue;
            };
            let c = self.currencies.entry(code).or_default();
            if !asset {
                let Some(sum) = c.total.event_amount.checked_add(projected) else {
                    continue;
                };
                c.total.events += 1;
                c.total.event_amount = sum;
                if let Some(date) = day {
                    let point = c.timeline.entry(date).or_default();
                    point.events += 1;
                    point.event_amount += projected;
                }
                continue;
            }
            let Some(sum) = c.total.asset_amount.checked_add(projected) else {
                continue;
            };
            c.total.assets += 1;
            c.total.asset_amount = sum;
            let category = c
                .categories
                .entry(asset_category(d).to_owned())
                .or_default();
            category.count += 1;
            category.projected += projected;
            if let Some(date) = day {
                let point = c.timeline.entry(date).or_default();
                point.assets += 1;
                point.asset_amount += projected;
            }
            for req in docs(d, "requests") {
                let user = text(req, "userId");
                if !user.is_empty()
                    && text(req, "status").eq_ignore_ascii_case("accepted")
                    && text(req, "requestKind").eq_ignore_ascii_case("borrow")
                {
                    c.borrowers.insert(user.to_owned());
                }
            }
        }
    }

    async fn products(&mut self, db: &Database, asset: bool, today: Date) -> Result<(), Error> {
        let (collection, filter, mut fields) = if asset {
            (
                "assets",
                doc! {},
                doc! {"assetId":1,"type":1,"category":1,"quantity":1,"requests.userId":1,"requests.status":1,"requests.requestKind":1},
            )
        } else {
            (
                "events",
                doc! {"ticketing":true,"generated":{"$ne":true}},
                doc! {"sourceId":1,"capacityTotal":1,"subEvents.optional":1,"subEvents.pricing":1},
            )
        };
        fields.extend(doc! {"_id":0,"pricing":1,"createdDate":1,"updatedDate":1});
        let mut rows = db
            .collection::<Document>(collection)
            .find(filter)
            .projection(fields)
            .await?;
        while let Some(row) = rows.try_next().await? {
            self.product(&row, asset, today);
        }
        Ok(())
    }
}
fn in_timeline(day: Date, today: Date) -> bool {
    day <= today && day > today - Duration::days(14)
}

pub async fn revenue(db: &Database) -> Result<Value, Error> {
    let now = OffsetDateTime::now_utc();
    let today = now.date();
    let mut a = Summary::default();
    a.products(db, false, today).await?;
    a.products(db, true, today).await?;
    let mut rows = candidates(db, false).await?;
    while let Some(row) = rows.try_next().await? {
        if row.simulated() {
            continue;
        }
        let Some((code, captured, refunded)) = payment_amounts(&row) else {
            continue;
        };
        let c = a.currencies.entry(code).or_default();
        let user = row.user_id.as_deref().unwrap_or("").trim();
        let source = row.source_id.as_deref().unwrap_or("").trim();
        if !c.total.add(captured, refunded, user) {
            continue;
        }
        if let Some(date) = payment_day(&row).filter(|v| in_timeline(*v, today)) {
            c.timeline
                .entry(date)
                .or_default()
                .add(captured, refunded, user);
        }
        if !user.is_empty() {
            if a.events.contains(source) {
                c.buyers.insert(user.to_owned());
            }
            if a.assets.contains(source) {
                c.borrowers.insert(user.to_owned());
            }
        }
    }
    let currencies = a
        .currencies
        .iter()
        .map(|(k, v)| v.dto(k, today))
        .collect::<Vec<_>>();
    Ok(
        json!({"generatedAtIso":iso(now),"rulesetVersion":protocol::RULESET,"commissionRateBasisPoints":protocol::RATE,"currencies":currencies}),
    )
}
