use super::{
    absolute_affinity::{number, rows, text},
    admin_param_fields::{apply, at, config, fields, put, section},
    admin_param_sections::{SECTIONS, Section},
    affinity_recompute_task::config_changed,
};
use crate::domain::{
    administration::service::admin_audience::other_admins,
    affinity::dto::admin_params::AdminParamsRequest,
};
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc, oid::ObjectId},
};
use myscoutee_base::{
    common::{duplicate_key, iso, redis::Client},
    domain::{
        accounts::AccountLogin,
        administration::{AdminTelemetryEvent, service::admin_telemetry},
        notifications::{NotificationDelivery, NotificationIntent},
    },
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use time::OffsetDateTime;
const CONFIGS: &str = "affinityConfigs";
const STORAGE: StatusCode = StatusCode::INTERNAL_SERVER_ERROR;

pub struct AdminParams<'a> {
    pub db: &'a Database,
    pub labels: &'a HashMap<String, String>,
    pub group: Option<&'a str>,
    pub publisher: Option<(&'a AccountLogin, bool, &'a Client)>,
}

struct Snapshot {
    active: Document,
    selected: Option<Document>,
    latest: i32,
    changes: HashMap<String, Document>,
}

fn version(row: &Document) -> i32 {
    (number(row, "version", 1.) as i32).max(1)
}
fn fallback<'a>(s: &'a str, default: &'a str) -> &'a str {
    if s.is_empty() { default } else { s }
}
impl Snapshot {
    fn meta(&self, key: &str) -> &Document {
        self.changes
            .get(key)
            .or_else(|| self.changes.get("seed"))
            .unwrap_or(&self.active)
    }
}

fn updated(summary: &str) -> bool {
    let mut it = summary.split_ascii_whitespace();
    it.next().is_some_and(|v| v.eq_ignore_ascii_case("updated"))
        && it
            .next_back()
            .is_some_and(|v| v.eq_ignore_ascii_case("parameters."))
        && it.next().is_some()
}

impl AdminParams<'_> {
    fn key(&self) -> &str {
        self.group.unwrap_or("default")
    }
    fn message(&self, key: &str) -> &str {
        self.labels.get(key).map(String::as_str).unwrap_or_default()
    }
    fn label(&self, key: &str) -> &str {
        self.message(&format!("admin.params.{key}"))
    }

    // The same scan selects the active config, newest metadata per section
    // and optional source for a revert, without returning all prior settings.
    async fn snapshot(&self, revert: i32) -> Result<Snapshot, StatusCode> {
        let mut facets = doc! {
        "current":[{"$group":{"_id":null,"latest":{"$max":"$version"},"row":{"$top":{"sortBy":{"active":-1,"version":-1},"output":"$$ROOT"}}}}],
        "changes":[{"$group":{"_id":{"$trim":{"input":{"$ifNull":["$changedSection",""]}}},"row":{"$first":{"version":"$version","changedUser":"$changedUser","changedDate":"$changedDate","changedSection":"$changedSection","changeSummary":"$changeSummary"}}}}]};
        if revert > 0 {
            facets.insert(
                "selected",
                vec![doc! {"$match":{"version":revert}}, doc! {"$limit":1}],
            );
        }
        let key = self.key();
        let mut cursor = self
            .db
            .collection::<Document>(CONFIGS)
            .aggregate([
                doc! {"$match":{"key":key}},
                doc! {"$sort":{"version":-1}},
                doc! {"$facet":facets},
            ])
            .await
            .map_err(|_| STORAGE)?;
        let mut data = cursor
            .try_next()
            .await
            .map_err(|_| STORAGE)?
            .unwrap_or_default();
        let mut changes = HashMap::<String, Document>::new();
        for entry in rows(&data, "changes") {
            let name = fallback(text(entry, "_id"), "seed");
            if let Ok(row) = entry.get_document("row")
                && changes
                    .get(name)
                    .is_none_or(|prior| version(prior) < version(row))
            {
                changes.insert(name.to_owned(), row.clone());
            }
        }
        let take = |data: &mut Document, k: &str| {
            data.get_array_mut(k).ok()?.pop().and_then(|v| {
                if let Bson::Document(d) = v {
                    Some(d)
                } else {
                    None
                }
            })
        };
        let mut current = take(&mut data, "current").unwrap_or_default();
        let latest = number(&current, "latest", 0.) as i32;
        let active = match current.remove("row") {
            Some(Bson::Document(d)) => d,
            _ => Document::new(),
        };
        Ok(Snapshot {
            active: config(active, key, self.labels),
            latest,
            changes,
            selected: take(&mut data, "selected").map(|v| config(v, key, self.labels)),
        })
    }

    fn describe(&self, row: &Document, key: &str, now: &str) -> Value {
        let v = version(row);
        let mut summary = text(row, "changeSummary").to_owned();
        if summary.is_empty() {
            summary = if text(row, "changedSection") == key {
                self.label(&format!("summary.updated.{key}")).into()
            } else {
                self.label("summary.version")
                    .replace("{version}", &v.to_string())
            };
        }
        let mut summary_key = String::new();
        if updated(&summary) {
            summary_key = format!("admin.params.summary.updated.{key}")
        } else if !summary.is_empty() {
            for name in [
                "initial.seed",
                "initial.defaults",
                "matching.raised",
                "profile.balanced",
                "events.adjusted",
                "assets.adjusted",
            ] {
                let k = format!("admin.params.summary.{name}");
                if self.message(&k) == summary {
                    summary_key = k;
                    break;
                }
            }
        }
        json!({"version":v,"changedDate":fallback(text(row,"changedDate"),now),"changedBy":fallback(text(row,"changedUser"),"system"),"summary":summary,"summaryKey":summary_key})
    }

    fn state(&self, s: &Snapshot, now: &str) -> Value {
        let mut sections = Vec::with_capacity(SECTIONS.len());
        for part in SECTIONS {
            let mut row = self.describe(s.meta(part.key), part.key, now);
            row["key"] = json!(part.key);
            let k = format!("admin.params.section.{}", part.key);
            row["label"] = json!(self.message(&k));
            row["labelKey"] = Value::String(k);
            row["fields"] = fields(part, &s.active, self.labels);
            sections.push(row);
        }
        let mut result = json!({"updatedDate":fallback(text(&s.active,"changedDate"),now)});
        result["sections"] = Value::Array(sections);
        result
    }

    async fn history(&self, s: &Section, now: &str) -> Result<Value, StatusCode> {
        let mut projection =
            doc! {"version":1,"changedUser":1,"changedSection":1,"changeSummary":1,"changedDate":1};
        for &path in s.paths {
            projection.insert(path, 1);
        }
        let filter = doc! {"key":self.key(),"changedSection":{"$in":[s.key,"seed","",null]}};
        let mut records: Vec<_> = self
            .db
            .collection::<Document>(CONFIGS)
            .find(filter)
            .projection(projection)
            .sort(doc! {"version":-1})
            .await
            .map_err(|_| STORAGE)?
            .try_collect()
            .await
            .map_err(|_| STORAGE)?;
        if records.is_empty() {
            records.push(self.snapshot(0).await?.active)
        }
        let active = version(
            records
                .iter()
                .find(|r| text(r, "changedSection") == s.key)
                .unwrap_or(&records[0]),
        );
        let mut versions = Vec::with_capacity(records.len());
        for record in records {
            let mut item = self.describe(&record, s.key, now);
            item["active"] = Value::Bool(version(&record) == active);
            item["configId"] = match record.get("_id") {
                Some(Bson::ObjectId(id)) => json!(id.to_hex()),
                Some(Bson::String(id)) => json!(id),
                _ => Value::Null,
            };
            item["fields"] = fields(s, &config(record, self.key(), self.labels), self.labels);
            versions.push(item);
        }
        let key = format!("admin.params.section.{}", s.key);
        let mut result = json!({"sectionKey":s.key,"label":self.message(&key),"labelKey":key});
        result["versions"] = Value::Array(versions);
        Ok(result)
    }

    pub async fn execute(&self, action: &str, q: AdminParamsRequest) -> Result<Value, StatusCode> {
        let now = iso(OffsetDateTime::now_utc());
        let part = section(q.section_key.as_deref().unwrap_or_default());
        if action == "history" {
            return self.history(part, &now).await;
        }
        let selected = if action == "revert" {
            q.version.unwrap_or_default()
        } else {
            0
        };
        let mut s = self.snapshot(selected).await?;
        let label = self.label(&format!("section.{}", part.key));
        let summary = match action {
            "save" => {
                if !apply(part, &mut s.active, q.fields.as_deref().unwrap_or_default()) {
                    return Err(StatusCode::BAD_REQUEST);
                }
                fallback(
                    q.summary.as_deref().unwrap_or_default().trim(),
                    self.label(&format!("summary.updated.{}", part.key)),
                )
                .to_owned()
            }
            "revert" => {
                if selected <= 0 || selected == version(s.meta(part.key)) {
                    return Ok(self.state(&s, &now));
                }
                let Some(source) = s.selected.take() else {
                    return Ok(self.state(&s, &now));
                };
                for &path in part.paths {
                    put(
                        &mut s.active,
                        path,
                        at(&source, path).cloned().unwrap_or(Bson::Null),
                    );
                }
                self.label("summary.reverted")
                    .replace("{section}", label)
                    .replace("{version}", &selected.to_string())
            }
            _ => return Ok(self.state(&s, &now)),
        };
        let actor = q.admin_user_id.as_deref().unwrap_or_default().trim();
        let key = self.key();
        let next = s.latest.max(0).checked_add(1).ok_or(STORAGE)?;
        let meta = doc! {"version":next,"changedSection":part.key,"changedDate":&now,"changedUser":fallback(actor,"system"),"changeSummary":&summary};
        s.active.extend(meta.clone());
        s.active.insert("_id", ObjectId::new());
        s.active.insert("active", true);
        s.active.insert("key", key);
        let c = self.db.collection::<Document>(CONFIGS);
        // Insert first so a conflict on the version index cannot retire the winner.
        if let Err(e) = c.insert_one(&s.active).await {
            return Err(if duplicate_key(&e) {
                StatusCode::CONFLICT
            } else {
                STORAGE
            });
        }
        if s.latest > 0 {
            c.update_many(
                doc! {"key":key,"active":true,"version":{"$lt":next}},
                doc! {"$set":{"active":false}},
            )
            .await
            .map_err(|_| STORAGE)?;
        }
        s.changes.insert(part.key.into(), meta);
        let entity = format!("{key}:{}", part.key);
        if let Some((_, demo, client)) = self.publisher {
            admin_telemetry::record(
                client,
                demo,
                self.group,
                AdminTelemetryEvent {
                    event_key: "admin.params.changed".into(),
                    domain: "jobs".into(),
                    entity_id: entity.clone(),
                    actor_user_id: fallback(actor, "system").into(),
                    amount: Some(1),
                    tags: BTreeMap::from([
                        ("sectionKey".into(), part.key.into()),
                        ("version".into(), next.to_string()),
                        ("changeKind".into(), action.into()),
                    ]),
                    ..Default::default()
                },
            )
            .await;
        }
        let delay = s
            .active
            .get_document("jobs")
            .map(|j| number(j, "configChangedDebounceSeconds", 900.) as i32)
            .unwrap_or(900);
        config_changed(self.db, key, self.group, actor, delay)
            .await
            .map_err(|_| STORAGE)?;
        if let Some((login, demo, _)) = self.publisher {
            let roles = login.roles(demo);
            let emails = if demo {
                vec![]
            } else {
                roles.settings.admin_emails()
            };
            let recipients = other_admins(self.db, demo, emails, actor)
                .await
                .map_err(|_| STORAGE)?;
            if !recipients.is_empty() {
                let body = self
                    .label("notification.saved")
                    .replace("{section}", label)
                    .replace("{actor}", fallback(actor, "system"));
                let image = "/assets/logo/heart.webp";
                roles
                    .outbox
                    .enqueue(&NotificationIntent {
                        r#type: "admin-params-changed".into(),
                        entity_type: "config".into(),
                        entity_id: entity,
                        recipient_scope: "admins".into(),
                        recipient_user_ids: recipients,
                        title: self
                            .message("notification.kind.admin-params-changed.title")
                            .into(),
                        body,
                        click_url: "/admin".into(),
                        icon_url: image.into(),
                        badge_url: image.into(),
                        tag: format!("admin-params-{}", part.key),
                        created_user: actor.into(),
                        payload: BTreeMap::from([
                            ("sectionKey".into(), part.key.into()),
                            ("sectionLabel".into(), label.into()),
                            ("version".into(), next.to_string()),
                            ("summary".into(), summary),
                            ("recomputeScope".into(), "config".into()),
                        ]),
                    })
                    .await
                    .map_err(|_| STORAGE)?;
            }
        }
        Ok(self.state(&s, &now))
    }
}
