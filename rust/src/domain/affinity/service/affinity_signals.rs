use super::absolute_affinity::{Multipliers, number, rows, text};
use crate::common::util::distance_util::haversine_meters;
use mongodb::bson::Document;
use myscoutee_base::{common::first_non_blank, domain::accounts::profile_strings};
use std::collections::{BTreeMap, HashSet};

struct Rule<'a> {
    field: &'a str,
    label: String,
    strategy: String,
    weight: f64,
}
pub(super) type DefaultRule = (&'static str, &'static str, &'static str, f64);
pub(super) const PROFILE: &[DefaultRule] = &[
    ("languages", "", "intersection", 2.),
    ("physique", "", "exact", 3.),
    (
        "profileDetails",
        "profile.details.interest",
        "intersection",
        2.,
    ),
    (
        "profileDetails",
        "profile.details.values",
        "intersection",
        3.,
    ),
    ("profileDetails", "profile.details.workout", "exact", 2.),
    (
        "experience",
        "profile.experience.workplace",
        "intersection",
        4.,
    ),
    (
        "experience",
        "profile.experience.profession",
        "intersection",
        3.,
    ),
    (
        "experience",
        "profile.experience.school",
        "intersection",
        4.,
    ),
    (
        "experience",
        "profile.experience.education",
        "intersection",
        2.,
    ),
];
pub(super) const IMPRESSIONS: &[DefaultRule] = &[
    ("member.personalityTraits", "", "trait-vector", 4.),
    ("member.vibeBadges", "", "intersection", 2.),
    ("member.categoryBadges", "", "intersection", 2.),
];
fn rules<'a>(cfg: &'a Document, key: &str, defaults: &[DefaultRule]) -> Vec<Rule<'a>> {
    if cfg.is_empty() {
        return defaults
            .iter()
            .map(|&(field, label, strategy, weight)| Rule {
                field,
                label: label.into(),
                strategy: strategy.into(),
                weight,
            })
            .collect();
    }
    rows(cfg, key)
        .filter_map(|row| {
            let field = text(row, "field");
            (!field.is_empty()).then(|| Rule {
                field,
                label: text(row, "labelKey").to_lowercase(),
                strategy: text(row, "strategy").to_lowercase(),
                weight: number(row, "multiplier", 1.),
            })
        })
        .collect()
}

// Missing evidence contributes no weight. A measured zero still counts.
#[derive(Default)]
pub(super) struct Signals {
    sum: f64,
    weight: f64,
}
impl Signals {
    pub fn add(&mut self, v: Option<f64>, weight: f64) {
        if let Some(value) = v.filter(|n| n.is_finite())
            && weight > 0.
        {
            self.sum += value.clamp(0., 1.) * weight;
            self.weight += weight
        }
    }
    pub fn mean(&self) -> Option<f64> {
        (self.weight > 0.).then(|| self.sum / self.weight)
    }
}
pub(super) fn harmonic(values: [Option<f64>; 2]) -> Option<f64> {
    let (mut total, mut count) = (0., 0.);
    for v in values.into_iter().flatten() {
        if v <= 0. {
            return Some(0.);
        }
        total += 1. / v.min(1.);
        count += 1.;
    }
    (count > 0.).then(|| count / total)
}
fn section<'a>(u: &'a Document, key: &str) -> Option<&'a Document> {
    let name = if key.starts_with("host.") {
        "host"
    } else {
        "member"
    };
    u.get_document("impressions").ok()?.get_document(name).ok()
}
fn values(u: &Document, x: Option<&Document>, rule: &Rule<'_>) -> HashSet<String> {
    let mut values = HashSet::new();
    let mut add = |s: &str| {
        if !s.trim().is_empty() {
            values.insert(s.trim().to_lowercase());
        }
    };
    match rule.field {
        "languages" => {
            for s in profile_strings(u, "languages") {
                add(&s)
            }
        }
        "physique" | "gender" | "horoscope" | "city" | "hostTier" | "traitLabel" => {
            add(text(u, rule.field))
        }
        "profileDetails" => {
            for row in rows(u, "profileDetails").flat_map(|g| rows(g, "rows")) {
                if !rule.label.is_empty() && text(row, "labelKey").to_lowercase() == rule.label {
                    add(text(row, "value"));
                    for s in profile_strings(row, "options") {
                        add(&s)
                    }
                }
            }
        }
        "experience" => {
            if let Some(profile) = x {
                for row in rows(profile, "entries") {
                    match (
                        text(row, "type").to_ascii_lowercase().as_str(),
                        rule.label.as_str(),
                    ) {
                        ("workspace", "profile.experience.workplace")
                        | ("school", "profile.experience.school") => add(text(row, "org")),
                        ("workspace", "profile.experience.profession")
                        | ("school", "profile.experience.education") => add(text(row, "title")),
                        _ => {}
                    }
                }
            }
        }
        key => {
            if let Some((
                "member" | "host",
                name @ ("vibeBadges" | "personalityBadges" | "categoryBadges"),
            )) = key.split_once('.')
                && let Some(s) = section(u, key)
            {
                for v in profile_strings(s, name) {
                    add(&v)
                }
            }
        }
    }
    values
}
fn overlap(a: HashSet<String>, b: HashSet<String>, exact: bool) -> Option<f64> {
    if a.is_empty() || b.is_empty() {
        return None;
    }
    let n = a.intersection(&b).count();
    Some(if exact {
        if n == 0 { 0. } else { 1. }
    } else {
        n as f64 / (a.len() + b.len() - n) as f64
    })
}
fn vector(u: &Document, key: &str) -> BTreeMap<String, f64> {
    let mut v = BTreeMap::new();
    if let Some(s) = section(u, key) {
        for row in rows(s, "personalityTraits") {
            let n = number(row, "percent", f64::NAN);
            if let Some(k) = first_non_blank([text(row, "id"), text(row, "label")])
                && n.is_finite()
            {
                v.insert(k.to_lowercase(), (n / 100.).clamp(0., 1.));
            }
        }
    }
    v
}
fn trait_cosine(a: &Document, b: &Document, key: &str) -> Option<f64> {
    let (a, b) = (vector(a, key), vector(b, key));
    let dot = a
        .iter()
        .map(|(k, x)| x * b.get(k).copied().unwrap_or_default())
        .sum::<f64>();
    let norm = |v: &BTreeMap<String, f64>| v.values().map(|x| x * x).sum::<f64>().sqrt();
    let denom = norm(&a) * norm(&b);
    (denom > 0.).then(|| dot / denom)
}

pub(super) struct Config<'a> {
    pub rating: Multipliers<'a>,
    profile: Vec<Rule<'a>>,
    impressions: Vec<Rule<'a>>,
    distance_strategy: String,
    distance_weight: f64,
    max_meters: f64,
    pub owner_context: f64,
}
impl<'a> Config<'a> {
    pub fn new(cfg: &'a Document, empty: &'a Document) -> Self {
        let d = cfg.get_document("distance").unwrap_or(empty);
        let limit = number(d, "maxMeters", 0.);
        Self {
            rating: Multipliers(cfg.get_document("rating").unwrap_or(empty)),
            profile: rules(cfg, "profileRules", PROFILE),
            impressions: rules(cfg, "impressionRules", IMPRESSIONS),
            distance_strategy: text(d, "strategy").to_lowercase(),
            distance_weight: Multipliers(cfg).get("distance", 5.),
            max_meters: if limit > 0. { limit } else { 50000. },
            owner_context: Multipliers(cfg).get("ownerContext", 3.),
        }
    }
    pub fn compatibility(
        &self,
        s: &mut Signals,
        a: &Document,
        b: &Document,
        x: Option<&Document>,
        y: Option<&Document>,
    ) {
        for r in &self.profile {
            if matches!(r.strategy.as_str(), "" | "intersection" | "exact") {
                s.add(
                    overlap(values(a, x, r), values(b, y, r), r.strategy == "exact"),
                    r.weight,
                )
            }
        }
        if let Some(d) = haversine_meters(a, b) {
            let ratio = (d / self.max_meters).min(1.);
            let value = match self.distance_strategy.as_str() {
                "exponential" => {
                    let floor = (-3_f64).exp();
                    ((-3. * ratio).exp() - floor) / (1. - floor)
                }
                "bucketed" => 1. - (10. * ratio).ceil() / 10.,
                _ => 1. - ratio,
            };
            s.add(Some(value), self.distance_weight)
        }
        for r in &self.impressions {
            match r.strategy.as_str() {
                "trait-vector" => s.add(trait_cosine(a, b, r.field), r.weight),
                "intersection" => s.add(
                    overlap(values(a, None, r), values(b, None, r), false),
                    r.weight,
                ),
                _ => {}
            }
        }
    }
}
fn section_confidence(s: &Document) -> Option<f64> {
    let mut signals = Signals::default();
    let avg = number(s, "averageRating", 0.);
    if avg > 0. {
        signals.add(Some(avg / if avg > 5. { 10. } else { 5. }), 1.)
    }
    for (key, max) in [
        ("peopleMet", 20.),
        ("totalEvents", 20.),
        ("repeatCount", 10.),
    ] {
        let n = number(s, key, -1.);
        if n >= 0. {
            signals.add(Some(n / max), 1.)
        }
    }
    let mut traits = Signals::default();
    for row in rows(s, "personalityTraits") {
        let n = number(row, "evidenceCount", -1.);
        if n >= 0. {
            traits.add(Some(n / 20.), 1.)
        }
    }
    signals.add(traits.mean(), 1.);
    Some(signals.mean()? * (1. - (number(s, "noShowCount", 0.).max(0.) * 0.2).min(0.8)))
}
pub(super) fn confidence(user: &Document) -> Option<f64> {
    let mut signals = Signals::default();
    for key in ["member.", "host."] {
        signals.add(section(user, key).and_then(section_confidence), 1.)
    }
    signals.mean()
}
