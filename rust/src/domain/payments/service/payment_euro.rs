use super::exchange_rate_store::observations;
use crate::domain::platform::service::job_group_scope::job_group;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, Regex, doc},
    error::Result,
};
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub(crate) fn number(row: &Document, key: &str) -> i64 {
    match row.get(key) {
        Some(Bson::Int32(n)) => i64::from(*n),
        Some(Bson::Int64(n)) => *n,
        Some(Bson::Double(n)) => *n as i64,
        _ => 0,
    }
}

pub async fn summary(db: &Database, owner: &str, affiliate: bool) -> Result<Value> {
    let user = db
        .collection::<Document>("users")
        .find_one(doc! {"userId":owner})
        .projection(doc! {"workspaceGroupId":1,"summaryCurrency":1})
        .await?
        .unwrap_or_default();
    let group = job_group(db, &user).await?;
    let currency = user
        .get_str("summaryCurrency")
        .ok()
        .filter(|s| s.len() == 3 && s.bytes().all(|c| c.is_ascii_uppercase()))
        .unwrap_or("EUR");
    let mut rows = observations(db, group).await?;
    let mut codes = BTreeSet::from(["EUR".to_string()]);
    let mut fallback = None;
    while let Some(row) = rows.try_next().await? {
        if let Ok(rates) = row.get_document("rates") {
            codes.extend(rates.keys().cloned());
            if row.get_bool("default") == Ok(true) && fallback.is_none() {
                fallback = rates.get_str(currency).ok().map(str::to_string)
            }
        }
    }
    let filter = if affiliate {
        doc! {"auditKind":"payment","affiliateOwnerUserId":owner,
        "provider":{"$not":Regex{pattern:r"^\s*cash\s*$".into(),options:"i".into()}},
        "status":{"$in":["approved","captured","partially_refunded","refunded"]}}
    } else {
        doc! {"auditKind":"payment","$or":[{"userId":owner},{"recipientUserId":owner}],"accountedSpentAmount":{"$gt":0}}
    };
    let mut pipeline = vec![doc! {"$match":filter}];
    let rate = if currency == "EUR" {
        Bson::Int32(1)
    } else {
        let id = match group {
            Some(g) => Bson::Document(doc! {"$concat":[format!("{g}:"),"$$rateDate"]}),
            None => Bson::String("$$rateDate".into()),
        };
        pipeline.push(
            doc! {"$lookup":{"from":"exchangeRates","let":{"rateDate":"$euro.rateDate"},
            "pipeline":[{"$match":{"$expr":{"$eq":["$_id",id]}}}],"as":"observation"}},
        );
        Bson::Document(
            doc! {"$convert":{"input":{"$ifNull":[{"$arrayElemAt":[format!("$observation.rates.{currency}"),0]},fallback]},"to":"decimal","onError":null,"onNull":null}},
        )
    };
    // Round each converted payment before summing, as in PaymentEuroService.
    let cents = |field: &str| doc! {"$round":[{"$multiply":[{"$toDecimal":{"$ifNull":[format!("$euro.{field}"),"0"]}},100,{"$ifNull":[rate.clone(),0]}]},0]};
    let available = doc! {"$and":[{"$ne":["$euro",null]},{"$ne":[rate.clone(),null]}]};
    pipeline.push(doc!{"$project":{"gross":cents("amount"),"refund":cents("refunded"),"payer":{"$eq":["$userId",owner]},"available":available}});
    pipeline.push(doc!{"$group":{"_id":null,"gross":{"$sum":"$gross"},"refunded":{"$sum":"$refund"},
   "outgoing":{"$sum":{"$cond":["$payer","$gross","$refund"]}},"incoming":{"$sum":{"$cond":["$payer","$refund","$gross"]}},
   "missing":{"$sum":{"$cond":["$available",0,1]}}}});
    let mut fields = doc! {"missing":1};
    for field in ["gross", "refunded", "outgoing", "incoming"] {
        fields.insert(field, doc! {"$toLong":format!("${field}")});
    }
    pipeline.push(doc! {"$project":fields});
    let row = db
        .collection::<Document>("payments")
        .aggregate(pipeline)
        .await?
        .try_next()
        .await?
        .unwrap_or_default();
    let gross = number(&row, "gross");
    let refund = number(&row, "refunded");
    Ok(
        json!({"currency":currency,"currencies":codes,"missingRates":number(&row,"missing"),
  "gross":gross as f64/100.0,"refunded":refund as f64/100.0,"net":(gross-refund) as f64/100.0,
  "incoming":number(&row,"incoming") as f64/100.0,"outgoing":number(&row,"outgoing") as f64/100.0}),
    )
}

pub(super) async fn euro_snapshot(
    db: &Database,
    user: &Document,
    amount: f64,
    currency: &str,
    day: time::Date,
) -> Option<Document> {
    let group = job_group(db, user).await.ok()?;
    let rows = observations(db, group).await.ok()?;
    quote_snapshot(rows, amount, currency, day).await
}
pub(super) async fn quote_snapshot<T: std::borrow::Borrow<Document>>(
    rows: impl futures_util::TryStream<Ok = T, Error = mongodb::error::Error> + Unpin,
    amount: f64,
    currency: &str,
    day: time::Date,
) -> Option<Document> {
    let (rate, date, source) = super::exchange_rate_store::payment_rate(rows, day, currency)
        .await
        .ok()??;
    let (minor, raw) = euro_amount(amount, &rate)?;
    Some(
        doc! {"rate":rate,"rateDate":date,"source":source,"amountMinor":minor,"refundedMinor":0_i64,"amount":raw,"refunded":"0"},
    )
}

pub(super) fn apply_euro_refund(euro: &mut Document, amount: f64) {
    if let Some((minor, raw)) = euro_amount(amount, euro.get_str("rate").unwrap_or_default()) {
        euro.insert("refundedMinor", minor);
        euro.insert("refunded", if minor == 0 { "0".to_owned() } else { raw });
    }
}
pub(super) fn euro_amount(amount: f64, rate: &str) -> Option<(i64, String)> {
    let rate_digits = rate
        .split_once('.')
        .map_or(0, |(_, frac)| frac.len() as u32);
    let units = rate.replace('.', "").parse::<u128>().ok()?;
    let cents = format!("{:.2}", amount.max(0.))
        .replace('.', "")
        .parse::<u128>()
        .ok()?;
    let product = cents.checked_mul(units)?;
    let scale = 10u128.checked_pow(rate_digits)?;
    let minor = i64::try_from(product.checked_add(scale / 2)? / scale).ok()?;
    let raw = if cents == 0 {
        "0".to_owned()
    } else {
        let mut raw = format!(
            "{}.{:0width$}",
            product / scale.checked_mul(100)?,
            product % scale.checked_mul(100)?,
            width = rate_digits as usize + 2
        );
        if cents % 10 == 0 {
            raw.pop();
        }
        raw
    };
    Some((minor, raw))
}
pub async fn select_currency(
    db: &Database,
    user: &Document,
    currency: &str,
) -> std::result::Result<(), super::payment::PaymentError> {
    let group = job_group(db, user).await?;
    let (codes, _) = super::exchange_rate_store::display_euro_rates(db, group).await?;
    if !codes.contains(currency) {
        return Err(axum::http::StatusCode::BAD_REQUEST.into());
    }
    let id = user
        .get_str("userId")
        .map_err(|_| axum::http::StatusCode::UNAUTHORIZED)?;
    db.collection::<Document>("users")
        .update_one(
            doc! {"userId":id},
            doc! {"$set":{"summaryCurrency":currency}},
        )
        .await?;
    Ok(())
}

use super::{
    event_checkout_basket::text, payment::payment_amount, payment_refund_calculator::payment_time,
};
use myscoutee_base::{
    common::{OwnerQuery, first_non_blank, iso},
    domain::{accounts::service::account_job_scopes::matching_owners, notifications::Outbox},
};
use time::OffsetDateTime;

// Read the workspace's rates once, then fence each update against concurrent refunds.
pub(super) async fn fill_missing_euro(outbox: &Outbox<'_>, refreshed: bool) -> Result<()> {
    let db = outbox.db;
    let payments = db.collection::<Document>("payments");
    let mut filter = doc! {"auditKind":"payment","euro":null,"accountedSpentAmount":{"$gt":0}};
    if !refreshed {
        let before = iso(OffsetDateTime::now_utc() - time::Duration::hours(1));
        filter.insert(
            "$or",
            vec![
                doc! {"euroCheckedAt":null},
                doc! {"euroCheckedAt":{"$lt":before}},
            ],
        );
    }
    let query = OwnerQuery {
        filter,
        sort: doc! {"euroCheckedAt":1},
        skip: 0,
        limit: 100,
    };
    let rows = query
        .find(
            &payments,
            |row| text(row, "userId"),
            |ids| matching_owners(db, outbox.routing, outbox.group, ids),
        )
        .await?;
    if rows.is_empty() {
        return Ok(());
    }
    let quotes: Vec<Document> = observations(db, outbox.group).await?.try_collect().await?;
    for row in rows {
        let mut fields = doc! {"euroCheckedAt":iso(OffsetDateTime::now_utc())};
        if let Some(euro) = missing_euro(&row, &quotes).await {
            fields.insert("euro", euro);
        }
        let filter = doc! {"_id":row.get("_id"),"version":row.get("version"),"euro":null};
        payments.update_one(filter, doc! {"$set":fields}).await?;
    }
    Ok(())
}

async fn missing_euro(row: &Document, quotes: &[Document]) -> Option<Document> {
    let refunded = payment_amount(row, "refundedAmount");
    match text(row, "status") {
        "authorized" | "approved" | "captured" | "partially_refunded" | "refunded" => {}
        "released" if refunded > 0. => {}
        _ => return None,
    }
    let day = first_non_blank([
        text(row, "capturedAtIso"),
        text(row, "gatewayApprovedAtIso"),
        text(row, "createdDate"),
    ])
    .and_then(payment_time)?
    .to_offset(time::UtcOffset::UTC)
    .date();
    let amount = payment_amount(row, "amount");
    let rows = futures_util::stream::iter(quotes.iter().map(Ok));
    let mut snapshot =
        quote_snapshot(rows, amount, &text(row, "currency").to_uppercase(), day).await?;
    if !text(row, "refundedAtIso").is_empty() {
        apply_euro_refund(&mut snapshot, amount.min(refunded))
    }
    Some(snapshot)
}
