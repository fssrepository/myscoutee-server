use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
    error::Result,
};
use std::collections::{BTreeMap, BTreeSet};
use time::{Duration, OffsetDateTime};

fn euros_per_unit(text: &str) -> Option<f64> {
    unit_price(text)?.parse().ok()
}
fn unit_price(text: &str) -> Option<String> {
    // Use fixed-point division for the same 16-place HALF_UP result as ExchangeRateStore.
    let (whole, frac) = text.split_once('.').unwrap_or((text, ""));
    let units = format!("{whole}{frac}").parse::<u128>().ok()?;
    let scale = 10u128.checked_pow(16 + frac.len() as u32)?;
    let rounded = scale.checked_add(units / 2)?.checked_div(units)?;
    Some(format!(
        "{}.{:016}",
        rounded / 10u128.pow(16),
        rounded % 10u128.pow(16)
    ))
}

pub async fn display_euro_rates(
    db: &Database,
    group: Option<&str>,
) -> Result<(BTreeSet<String>, BTreeMap<String, f64>)> {
    let mut rows = observations(db, group).await?;
    let today = OffsetDateTime::now_utc().date();
    let start = (today - Duration::days(7)).to_string();
    let end = today.to_string();
    let mut codes = BTreeSet::from(["EUR".to_owned()]);
    let mut selected = BTreeMap::new();
    let mut fallback = Document::new();
    while let Some(row) = rows.try_next().await? {
        let Ok(values) = row.get_document("rates") else {
            continue;
        };
        codes.extend(values.keys().cloned());
        if row.get_bool("default") == Ok(true) {
            fallback = values.clone();
            continue;
        }
        let date = row
            .get_str("date")
            .or_else(|_| row.get_str("_id"))
            .unwrap_or("");
        if date < start.as_str() || date > end.as_str() {
            continue;
        }
        selected.insert("EUR".to_owned(), 1.);
        add_quotes(&mut selected, values);
    }
    add_quotes(&mut selected, &fallback);
    selected.entry("EUR".to_string()).or_insert(1.);
    Ok((codes, selected))
}

fn add_quotes(selected: &mut BTreeMap<String, f64>, values: &Document) {
    for (code, v) in values {
        if !selected.contains_key(code)
            && let Some(rate) = v.as_str().and_then(euros_per_unit)
        {
            selected.insert(code.clone(), rate);
        }
    }
}

pub(super) async fn observations(
    db: &Database,
    group: Option<&str>,
) -> Result<mongodb::Cursor<Document>> {
    db.collection::<Document>("exchangeRates")
        .find(doc! {"baseGroupId":group})
        .sort(doc! {"_id":-1})
        .limit(400)
        .await
}

pub(super) async fn payment_rate<T: std::borrow::Borrow<Document>>(
    mut rows: impl futures_util::TryStream<Ok = T, Error = mongodb::error::Error> + Unpin,
    day: time::Date,
    currency: &str,
) -> Result<Option<(String, String, String)>> {
    let start = (day - Duration::days(7)).to_string();
    let end = day.to_string();
    let mut fallback = None;
    while let Some(item) = rows.try_next().await? {
        let row = item.borrow();
        let date = row
            .get_str("date")
            .or_else(|_| row.get_str("_id"))
            .unwrap_or_default();
        let source = row.get_str("source").unwrap_or_default();
        let rate = row
            .get_document("rates")
            .ok()
            .and_then(|rates| rates.get_str(currency).ok());
        if row.get_bool("default") == Ok(true) {
            fallback = rate
                .and_then(unit_price)
                .map(|p| (p, date.to_owned(), source.to_owned()));
            continue;
        }
        if date < start.as_str() || date > end.as_str() {
            continue;
        }
        if currency == "EUR" {
            return Ok(Some(("1".to_owned(), date.to_owned(), source.to_owned())));
        }
        if let Some(rate) = rate {
            return Ok(unit_price(rate).map(|p| (p, date.to_owned(), source.to_owned())));
        }
    }
    Ok(fallback.or_else(|| (currency == "EUR").then_some(("1".to_owned(), end, "EUR".to_owned()))))
}

pub(super) async fn save_observations(
    db: &Database,
    group: Option<&str>,
    rows: Vec<Document>,
) -> Result<()> {
    let ns = db.collection::<Document>("exchangeRates").namespace();
    let writes = rows
        .into_iter()
        .map(|mut row| {
            let date = row.get_str("_id").unwrap_or_default().to_owned();
            let id = group
                .map(|g| format!("{g}:{date}"))
                .unwrap_or_else(|| date.clone());
            row.insert("_id", &id);
            row.insert("date", date);
            row.insert("baseGroupId", group);
            mongodb::options::UpdateOneModel::builder()
                .namespace(ns.clone())
                .filter(doc! {"_id":id})
                .update(doc! {"$setOnInsert":row})
                .upsert(true)
                .build()
        })
        .collect::<Vec<_>>();
    if !writes.is_empty() {
        db.client().bulk_write(writes).ordered(true).await?;
    }
    Ok(())
}
