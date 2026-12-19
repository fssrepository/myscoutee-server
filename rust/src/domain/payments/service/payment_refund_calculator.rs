use super::event_checkout_basket::{stored_amount, text};
use crate::{
    common::dto::shared_dtos::{
        PricingCancellationPolicy as Policy, PricingCancellationRule as Rule,
    },
    domain::payments::api::service_slot_pricing::{money, price_key},
};
use mongodb::bson::Document;
use myscoutee_base::common::{first_non_blank, parse_exact_instant};
use serde::Serialize;
use time::{Date, Duration, Month, OffsetDateTime};

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RefundPreview {
    #[serde(skip)]
    pub(super) no_policy: bool,
    pub paid_amount: f64,
    pub refundable_amount: f64,
    pub retained_amount: f64,
    pub currency: String,
    pub status: String,
    pub rule_id: Option<String>,
    pub rule_offset_unit: Option<String>,
    pub rule_offset_value: Option<i32>,
    pub refund_kind: Option<String>,
    pub refund_value: Option<f64>,
    pub rule_description: String,
}

pub(super) fn payment_time(raw: &str) -> Option<OffsetDateTime> {
    let raw = raw.trim();
    parse_exact_instant(raw).or_else(|| {
        if raw.len() == 16 {
            parse_exact_instant(&format!("{raw}:00Z"))
        } else {
            parse_exact_instant(&format!("{raw}Z"))
        }
    })
}
fn field<'a>(v: &'a Option<String>, fallback: &'a str) -> &'a str {
    v.as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback)
}
fn refund_amount(amount: Option<f64>) -> f64 {
    money(amount.unwrap_or_default().max(0.))
}
fn deadline(start: OffsetDateTime, rule: &Rule) -> Option<OffsetDateTime> {
    let offset = i64::from(rule.offset_value.unwrap_or_default().max(0));
    match field(&rule.offset_unit, "days") {
        "hours" => start.checked_sub(Duration::hours(offset)),
        "weeks" => start.checked_sub(Duration::weeks(offset)),
        "months" => {
            let month_index =
                i64::from(start.year()) * 12 + i64::from(start.month() as u8) - 1 - offset;
            let year = i32::try_from(month_index.div_euclid(12)).ok()?;
            let month = Month::try_from((month_index.rem_euclid(12) + 1) as u8).ok()?;
            let day = start.day().min(time::util::days_in_month(month, year));
            Some(start.replace_date(Date::from_calendar_date(year, month, day).ok()?))
        }
        _ => start.checked_sub(Duration::days(offset)),
    }
}
impl RefundPreview {
    fn apply_rule(&mut self, rule: &Rule) {
        self.rule_offset_unit = Some(field(&rule.offset_unit, "days").to_owned());
        self.rule_offset_value = Some(rule.offset_value.unwrap_or_default().max(0));
        self.refund_kind = Some(field(&rule.refund_kind, "percent").to_owned());
        self.refund_value = rule.refund_value;
    }
    fn set_refund(&mut self, amount: f64) {
        self.refundable_amount = amount;
        self.retained_amount = money((self.paid_amount - amount).max(0.));
        self.status = if amount <= 0. {
            "not_eligible"
        } else if amount >= self.paid_amount {
            "full"
        } else {
            "partial"
        }
        .to_owned();
    }
}

pub(super) fn payment_refund_preview(
    row: &Document,
    policy: Option<&Policy>,
    now: OffsetDateTime,
    use_stored: bool,
) -> RefundPreview {
    let paid = refund_amount(stored_amount(row, "amount"));
    let mut p = RefundPreview {
        paid_amount: paid,
        retained_amount: paid,
        currency: first_non_blank([text(row, "currency")])
            .unwrap_or("USD")
            .to_uppercase(),
        status: "not_eligible".to_owned(),
        ..Default::default()
    };
    let refund = stored_amount(row, "refundedAmount");
    let refunded = refund_amount(refund);
    let request = text(row, "refundRequestStatus");
    let finalized = refunded > 0.
        && matches!(
            text(row, "status").to_ascii_lowercase().as_str(),
            "released" | "refunded" | "partially_refunded"
        );
    let rules = policy
        .and_then(|policy| policy.rules.as_deref())
        .unwrap_or_default();
    if use_stored && refund.is_some() && (matches!(request, "pending" | "approved") || finalized) {
        p.set_refund(paid.min(refunded));
        if let Some(currency) = first_non_blank([text(row, "refundCurrency")]) {
            p.currency = currency.to_uppercase();
        }
        if let Some(id) = first_non_blank([text(row, "refundRuleId")]) {
            p.rule_id = Some(id.to_owned());
            if let Some(rule) = rules.iter().find(|r| field(&r.id, "") == id) {
                p.apply_rule(rule);
            }
        }
        p.rule_description = first_non_blank([text(row, "refundNote")])
            .unwrap_or("The recorded refund amount was returned to the payer.")
            .to_owned();
        return p;
    }
    if paid <= 0. {
        p.status = "none".to_owned();
        p.rule_description = "This payment has no refundable amount.".to_owned();
        return p;
    }
    if text(row, "fulfillmentKind") == "cash-receipt" {
        let remaining = if text(row, "status") == "deleted" {
            0.
        } else {
            (paid - refunded).max(0.)
        };
        p.set_refund(remaining);
        if remaining > 0. {
            p.status = "full".to_owned();
        }
        p.rule_id = Some("cash-receipt".to_owned());
        p.refund_kind = Some("full".to_owned());
        p.refund_value = Some(100.);
        p.rule_description = "Cash receipt refund.".to_owned();
        return p;
    }
    let Some(start) = payment_time(text(row, "bookingStartAtIso"))
        .filter(|_| policy.is_some_and(|p| p.enabled == Some(true)))
    else {
        p.no_policy = true;
        p.rule_description = "No cancellation refund policy applies to this payment.".to_owned();
        return p;
    };
    let Some((_, rule)) = rules
        .iter()
        .filter_map(|r| deadline(start, r).map(|d| (d, r)))
        .filter(|(d, _)| now <= *d)
        .min_by_key(|(d, _)| *d)
    else {
        p.rule_description =
            "The refund request is outside the configured refund windows.".to_owned();
        return p;
    };
    p.apply_rule(rule);
    p.rule_id = first_non_blank([field(&rule.id, "")]).map(str::to_owned);
    let window = format!(
        "{} {} before start",
        rule.offset_value.unwrap_or_default().max(0),
        field(&rule.offset_unit, "days")
    );
    let value = refund_amount(rule.refund_value);
    let (amount, description) = match field(&rule.refund_kind, "percent") {
        "full" => (
            paid,
            format!("Full refund when requested at least {window}."),
        ),
        "fixed_amount" => (
            paid.min(value),
            format!(
                "Refund {} when requested at least {window}.",
                price_key(value)
            ),
        ),
        "none" => (0., format!("No refund under the {window} rule.")),
        _ => (
            money(paid * value.min(100.) / 100.),
            format!(
                "Refund {}% when requested at least {window}.",
                price_key(value)
            ),
        ),
    };
    p.set_refund(amount);
    p.rule_description = description;
    p
}
