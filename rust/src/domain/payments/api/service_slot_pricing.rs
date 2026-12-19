use crate::{
    common::dto::shared_dtos::{PricingAction, PricingConfig, PricingTimeRule},
    domain::events::dto::events_dtos::PricingSummaryRow,
};
use mongodb::{
    bson::{self, Document},
    error::Result,
};
use myscoutee_base::common::parse_exact_instant;
use time::OffsetDateTime;

pub struct PricingSnapshot {
    pub amount: f64,
    pub currency: String,
    pub rows: Vec<PricingSummaryRow>,
}
#[derive(Default)]
pub struct SlotPricing<'a> {
    pub requested_template: &'a str,
    pub template: &'a str,
    pub starts_at: &'a str,
    pub base_key: &'a str,
    pub base_label: &'a str,
    pub capacity: i32,
    pub accepted: i32,
    pub vip_eligible: bool,
}
fn text(v: &Option<String>) -> &str {
    v.as_deref().unwrap_or_default().trim()
}
fn first<'a>(s: &'a str, default: &'a str) -> &'a str {
    if s.trim().is_empty() {
        default.trim()
    } else {
        s.trim()
    }
}
fn value(v: Option<f64>) -> f64 {
    v.filter(|n| n.is_finite()).unwrap_or_default().max(0.)
}
pub fn money(v: f64) -> f64 {
    (v * 100. + 0.5).floor() / 100.
}
fn price_number(v: f64) -> String {
    price_key(money(v))
}
pub fn price_key(n: f64) -> String {
    if n.abs() >= 1e7 || n != 0.0 && n.abs() < 1e-3 {
        let s = format!("{n:E}");
        if let Some((head, exp)) = s.split_once('E') {
            if !head.contains('.') {
                return format!("{head}.0E{exp}");
            }
        }
        return s;
    }
    format!("{n:?}")
}
fn applies_to_slot(scope: &Option<String>, ids: &Option<Vec<String>>, template: &str) -> bool {
    text(scope) != "selected_slots"
        || !template.is_empty() && ids.iter().flatten().any(|id| id.trim() == template)
}
fn matches_time(rule: &PricingTimeRule, hours: f64, template: &str, start: &str) -> bool {
    if !applies_to_slot(&rule.applies_to, &rule.slot_ids, template) {
        return false;
    }
    if text(&rule.trigger) == "specific_date" {
        let from = text(&rule.specific_date_start);
        let to = text(&rule.specific_date_end);
        return !from.is_empty()
            && !to.is_empty()
            && start.get(..10).is_some_and(|s| s >= from && s <= to);
    }
    let window = f64::from(rule.offset_value.unwrap_or_default().max(0));
    hours
        <= if text(&rule.trigger) == "hours_before_start" {
            window
        } else {
            window * 24.
        }
}
impl PricingSnapshot {
    fn add(&mut self, key: &str, label: &str, detail: Option<String>, amount: f64) {
        self.rows.push(PricingSummaryRow {
            key: key.to_owned(),
            label: label.to_owned(),
            detail,
            amount: Some(money(amount)),
            currency: self.currency.clone(),
            multiplier: 1,
        })
    }
    fn apply(
        &mut self,
        kind: &str,
        id: &Option<String>,
        action: Option<&PricingAction>,
        preview: bool,
    ) {
        let before = self.amount;
        let (next, detail) = pricing_adjustment(before, action, preview);
        self.amount = next;
        let key = if preview && text(id).is_empty() {
            uuid::Uuid::new_v4().to_string()
        } else {
            first(text(id), "rule").to_owned()
        };
        let label = match (preview, kind) {
            (true, "time") => "Time pricing".to_owned(),
            (true, _) => "Demand pricing".to_owned(),
            _ => format!("pricing.{kind}.adjustment"),
        };
        self.add(
            &format!("{kind}:{key}"),
            &label,
            Some(detail),
            self.amount - before,
        );
    }
    pub fn finish_rounding(mut self, cfg: Option<&PricingConfig>, key: &str) -> Self {
        let rounded = match cfg.map(|c| text(&c.rounding)) {
            Some("whole") => self.amount.round(),
            Some("half") => (self.amount * 2.).round() / 2.,
            _ => money(self.amount),
        };
        if rounded != self.amount {
            self.add(
                first(key, "rounding"),
                "pricing.rounding",
                None,
                rounded - self.amount,
            );
        }
        self.amount = money(rounded);
        self
    }
}
pub fn calculate_slot_pricing(
    config: Option<&PricingConfig>,
    slot: SlotPricing<'_>,
    now: OffsetDateTime,
) -> PricingSnapshot {
    calculate(config, slot, now, false)
}
pub fn preview_slot_pricing(
    config: Option<&PricingConfig>,
    slot: SlotPricing<'_>,
    now: OffsetDateTime,
) -> PricingSnapshot {
    let (key, label) = if slot.template.trim().is_empty() {
        ("base".to_owned(), "Base price")
    } else {
        (format!("base:{}", slot.template.trim()), "Slot base price")
    };
    let mut p = calculate(
        config,
        SlotPricing {
            base_key: &key,
            base_label: label,
            vip_eligible: false,
            ..slot
        },
        now,
        true,
    );
    p.amount = money(p.amount);
    p
}
fn pricing_value(v: Option<f64>, preview: bool) -> f64 {
    if preview {
        v.unwrap_or_default()
    } else {
        value(v)
    }
}
fn calculate(
    config: Option<&PricingConfig>,
    slot: SlotPricing<'_>,
    now: OffsetDateTime,
    preview: bool,
) -> PricingSnapshot {
    let currency = first(
        config.map(|cfg| text(&cfg.currency)).unwrap_or_default(),
        "USD",
    )
    .to_uppercase();
    let mut p = PricingSnapshot {
        amount: 0.,
        currency,
        rows: Vec::new(),
    };
    let Some(cfg) = config.filter(|c| c.enabled != Some(false)) else {
        return p;
    };
    let template = first(slot.requested_template, slot.template);
    p.amount = pricing_value(cfg.base_price, preview);
    if !template.is_empty() && cfg.slot_pricing_enabled == Some(true) {
        if let Some(price) = cfg
            .slot_overrides
            .iter()
            .flatten()
            .filter(|o| text(&o.slot_id) == template)
            .find_map(|o| o.price)
        {
            p.amount = pricing_value(Some(price), preview);
        }
    }
    let vip = cfg
        .audience
        .as_ref()
        .filter(|a| slot.vip_eligible && a.enabled == Some(true));
    let mut label = first(slot.base_label, "pricing.base.price");
    if let Some(price) = vip.and_then(|a| a.vip_price) {
        p.amount = value(Some(price));
        label = "pricing.vip.price";
    }
    p.add(first(slot.base_key, "base"), label, None, p.amount);
    let mode = text(&cfg.mode).to_lowercase();
    if vip.is_none()
        && matches!(mode.as_str(), "demand-based" | "hybrid")
        && cfg.demand_rules_enabled == Some(true)
    {
        let filled = if slot.capacity > 0 {
            (f64::from(slot.accepted.max(0)) / f64::from(slot.capacity) * 100.).round() as i32
        } else {
            0
        };
        for r in cfg.demand_rules.iter().flatten() {
            if !applies_to_slot(&r.applies_to, &r.slot_ids, template) {
                continue;
            }
            let threshold = r.capacity_filled_percent.unwrap_or_default().max(0);
            let applies = if text(&r.operator) == "lte" {
                filled <= threshold
            } else {
                filled >= threshold
            };
            if applies {
                p.apply("demand", &r.id, r.action.as_ref(), preview);
            }
        }
    }
    if vip.is_none()
        && matches!(mode.as_str(), "time-based" | "hybrid")
        && cfg.time_rules_enabled == Some(true)
    {
        let hours = parse_exact_instant(slot.starts_at)
            .map(|t| {
                let ms = t.unix_timestamp_nanos() / 1000000 - now.unix_timestamp_nanos() / 1000000;
                (ms as f64 / 3600000.).round().max(0.)
            })
            .unwrap_or_default();
        for r in cfg.time_rules.iter().flatten() {
            if matches_time(r, hours, template, slot.starts_at) {
                p.apply("time", &r.id, r.action.as_ref(), preview);
            }
        }
    }
    if let Some(percent) = vip
        .and_then(|a| a.invite_only_discount_percent)
        .map(|n| n.clamp(0, 100))
        .filter(|n| *n > 0)
    {
        let before = p.amount;
        p.amount *= 1. - f64::from(percent) / 100.;
        p.add(
            "invitation",
            "pricing.invite.discount.percent",
            Some(format!("-{percent}%")),
            p.amount - before,
        );
    }
    if let Some(min) = cfg
        .min_price
        .map(|n| pricing_value(Some(n), preview))
        .filter(|n| *n > p.amount)
    {
        p.add(
            "min-price",
            if preview {
                "Minimum price"
            } else {
                "pricing.minimum"
            },
            None,
            min - p.amount,
        );
        p.amount = min;
    }
    if let Some(max) = cfg
        .max_price
        .map(|n| pricing_value(Some(n), preview))
        .filter(|n| *n < p.amount)
    {
        p.add(
            "max-price",
            if preview {
                "Maximum price"
            } else {
                "pricing.maximum"
            },
            None,
            max - p.amount,
        );
        p.amount = max;
    }
    p
}
pub fn quote_service_slot(
    cfg: Option<&PricingConfig>,
    template: &str,
    start: &str,
    occupied: i32,
    now: OffsetDateTime,
) -> PricingSnapshot {
    calculate_slot_pricing(
        cfg,
        SlotPricing {
            template,
            starts_at: start,
            capacity: 1,
            accepted: occupied,
            ..Default::default()
        },
        now,
    )
    .finish_rounding(cfg, "rounding")
}
pub fn pricing_adjustment(
    before: f64,
    action: Option<&PricingAction>,
    preview: bool,
) -> (f64, String) {
    let v = pricing_value(action.and_then(|a| a.value), preview);
    let n = price_number(v);
    let (price, detail) = match action.map(|a| text(&a.kind)) {
        None if preview => (before, format!("+{n}%")),
        None => (money(before), format!("+{n}%")),
        Some("set_exact_price") => (
            v,
            if preview {
                format!("Set to {n}")
            } else {
                format!("= {n}")
            },
        ),
        Some("increase_amount") => (before + v, format!("+{n}")),
        Some("decrease_amount") => (before - v, format!("-{n}")),
        Some("decrease_percent") => (before * (1. - v / 100.), format!("-{n}%")),
        _ => (before * (1. + v / 100.), format!("+{n}%")),
    };
    (price.max(0.), detail)
}
pub fn read_pricing(row: &Document) -> Result<Option<PricingConfig>> {
    match row.get_document("pricing") {
        Ok(cfg) => Ok(Some(bson::from_document(cfg.clone())?)),
        Err(_) => Ok(None),
    }
}
