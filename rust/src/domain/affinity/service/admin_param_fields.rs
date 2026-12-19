use super::{
    absolute_affinity::{rows, text},
    admin_param_sections::{Field, SECTIONS, Section},
    affinity_signals::{DefaultRule, IMPRESSIONS, PROFILE},
};
use crate::domain::affinity::dto::admin_params::AdminParamField;
use mongodb::bson::{Bson, Document, doc};
use serde_json::{Value, json};
use std::collections::HashMap;
pub(super) type Labels = HashMap<String, String>;
const STRATEGIES: [&str; 3] = ["linear", "exponential", "bucketed"];

pub(super) fn section(key: &str) -> &'static Section {
    SECTIONS
        .iter()
        .find(|s| s.key.eq_ignore_ascii_case(key.trim()))
        .unwrap_or(&SECTIONS[0])
}

impl Field {
    fn path(&self) -> String {
        if matches!(self.key, "distance.multiplier" | "distance.strategy") {
            self.key.to_owned()
        } else if self.max != 0 {
            self.key.replace("jobs.process.", "jobs.")
        } else {
            format!("{}.multiplier", self.key)
        }
    }
}

pub(super) fn at<'a>(mut row: &'a Document, path: &str) -> Option<&'a Bson> {
    let mut parts = path.split('.').peekable();
    while let Some(k) = parts.next() {
        if parts.peek().is_none() {
            return row.get(k);
        }
        row = row.get_document(k).ok()?;
    }
    None
}
pub(super) fn put(row: &mut Document, path: &str, value: Bson) {
    if let Some((head, tail)) = path.split_once('.') {
        if !matches!(row.get(head), Some(Bson::Document(_))) {
            row.insert(head, Document::new());
        }
        put(row.get_document_mut(head).unwrap(), tail, value);
    } else {
        row.insert(path, value);
    }
}

fn default_rules(items: &[DefaultRule], group: &str) -> Vec<Document> {
    items
        .iter()
        .map(|&(field, label, strategy, weight)| {
            let name = if field == "experience" {
                "experience"
            } else {
                group
            };
            let mut row = doc! {"group":name,"field":field,"multiplier":weight,"strategy":strategy};
            if !label.is_empty() {
                row.insert("labelKey", label);
            }
            row
        })
        .collect()
}

pub(super) fn config(mut row: Document, key: &str, labels: &Labels) -> Document {
    let create = row.is_empty();
    if create {
        row = doc! {"key":key,"active":true,"version":1,"changedSection":"seed","changeSummary":labels.get("admin.params.summary.initial.defaults"),
        "profileRules":default_rules(PROFILE,"profile"),"impressionRules":default_rules(IMPRESSIONS,"traits")};
    }
    for s in SECTIONS {
        if !create && !matches!(s.key, "notifications" | "jobs") {
            continue;
        }
        for f in s.fields {
            if f.group == "policy" {
                continue;
            }
            let path = f.path();
            if !matches!(at(&row, &path), None | Some(Bson::Null)) {
                continue;
            }
            let value = if f.key == "distance.strategy" {
                Bson::String("linear".into())
            } else if f.max != 0 {
                Bson::Int32(f.initial as i32)
            } else {
                Bson::Double(f.initial)
            };
            put(&mut row, &path, value);
        }
    }
    row
}

fn segment(name: &str) -> String {
    let mut value = String::new();
    let (mut gap, mut lower) = (false, false);
    for c in name.chars() {
        if !c.is_ascii_alphanumeric() {
            gap = true;
            lower = false;
            continue;
        }
        if !value.is_empty() && (gap || lower && c.is_ascii_uppercase()) {
            value.push('.')
        }
        lower = !c.is_ascii_uppercase();
        gap = false;
        value.push(c.to_ascii_lowercase());
    }
    value
}

pub(super) fn fields(section: &Section, row: &Document, labels: &Labels) -> Value {
    let mut result = Vec::with_capacity(section.fields.len());
    let label = |k: &str| labels.get(k).map(String::as_str).unwrap_or_default();
    let mut append = |key: &str,
                      name: &str,
                      group: &str,
                      group_key: &str,
                      strategy: &str,
                      value: Option<&Bson>,
                      unit: &str,
                      readonly: bool| {
        let sk = if strategy.is_empty() {
            String::new()
        } else {
            format!("admin.params.strategy.{strategy}")
        };
        let mut options = Vec::new();
        let is_text = readonly || key == "distance.strategy";
        if key == "distance.strategy" {
            for option in STRATEGIES {
                let label_key = format!("admin.params.strategy.{option}");
                options
                    .push(json!({"value":option,"label":label(&label_key),"labelKey":label_key}));
            }
        }
        result.push(json!({"key":key,"label":name,"labelKey":format!("admin.params.field.{key}"),"group":group,"groupKey":format!("admin.params.group.{group_key}"),"valueType":if is_text{"text"}else{"number"},
 "numberValue":(!is_text).then_some(value),"textValue":is_text.then_some(value),"unit":(!is_text).then_some(unit),"strategy":strategy,"strategyKey":sk,"options":options,"readOnly":readonly}));
    };
    if section.key == "profile" {
        for prefix in ["profileRules", "impressionRules"] {
            for (i, rule) in rows(row, prefix).enumerate() {
                let mut name = text(rule, "labelKey");
                if name.is_empty() {
                    name = text(rule, "field")
                }
                let fallback;
                if name.is_empty() {
                    fallback = format!("{} {}", label("admin.params.rule"), i + 1);
                    name = &fallback;
                }
                let mut group = text(rule, "group");
                let code = if group.is_empty() {
                    let k = if prefix == "profileRules" {
                        "profile.fields"
                    } else {
                        "traits"
                    };
                    group = label(&format!("admin.params.group.{k}"));
                    k.into()
                } else {
                    segment(group)
                };
                append(
                    &format!("{prefix}.{i}"),
                    name,
                    group,
                    &code,
                    text(rule, "strategy"),
                    rule.get("multiplier"),
                    "x",
                    false,
                );
            }
        }
    }
    for f in section.fields {
        let readonly = f.group == "policy";
        let policy;
        let value = if readonly {
            policy = Bson::String(
                label(&format!(
                    "admin.params.policy.{}",
                    f.key.trim_start_matches("jobs.policy.")
                ))
                .into(),
            );
            Some(&policy)
        } else {
            at(row, &f.path())
        };
        let strategy = if f.key == "distance.strategy" {
            value.and_then(Bson::as_str).unwrap_or_default()
        } else {
            ""
        };
        append(
            f.key,
            label(&format!("admin.params.field.{}", f.key)),
            label(&format!("admin.params.group.{}", f.group)),
            f.group,
            strategy,
            value,
            f.unit,
            readonly,
        );
    }
    Value::Array(result)
}

pub(super) fn apply(s: &Section, row: &mut Document, items: &[Option<AdminParamField>]) -> bool {
    let indexed: HashMap<_, _> = items
        .iter()
        .flatten()
        .filter_map(|v| Some((v.key.as_deref()?.trim(), v)))
        .collect();
    if s.key == "profile" {
        for prefix in ["profileRules", "impressionRules"] {
            if let Ok(rules) = row.get_array_mut(prefix) {
                for (i, rule) in rules.iter_mut().enumerate() {
                    if let Some(n) = indexed
                        .get(format!("{prefix}.{i}").as_str())
                        .and_then(|v| v.number_value)
                        && let Some(doc) = rule.as_document_mut()
                    {
                        doc.insert("multiplier", n);
                    }
                }
            }
        }
    }
    for f in s.fields {
        let Some(item) = indexed.get(f.key) else {
            continue;
        };
        if f.group == "policy" {
            continue;
        }
        if f.key == "distance.strategy" {
            let strategy = item
                .text_value
                .as_deref()
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase();
            if !STRATEGIES.contains(&strategy.as_str()) {
                return false;
            }
            put(row, f.key, Bson::String(strategy));
            continue;
        }
        if let Some(n) = item.number_value.filter(|v| v.is_finite()) {
            let value = if f.max > 0 {
                Bson::Int32(((n + 0.5).floor() as i32).clamp(f.min, f.max))
            } else {
                Bson::Double(n)
            };
            put(row, &f.path(), value);
        }
    }
    true
}
