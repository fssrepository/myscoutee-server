use crate::domain::{
    content::service::idea_html::clean_help_html, help::dto::help_center_dtos::RevisionSave,
};
use axum::http::StatusCode;
use mongodb::{
    Database,
    bson::{Document, doc, oid::ObjectId},
};
use myscoutee_base::{
    common::{duplicate_key, iso, mongo_id, redis::Client},
    domain::{
        administration::{AdminTelemetryEvent, service::admin_telemetry},
        help::{self, Config, HelpCenterRevision, HelpCenterSection},
        localization::Cache,
    },
};
use serde_json::Value;
use std::collections::HashMap;
use time::OffsetDateTime;

pub(super) const REVISIONS: &str = HelpCenterRevision::COLLECTION;
pub(super) const AUDIT: &str = "helpCenterAudit";
pub(super) const STORAGE: StatusCode = StatusCode::INTERNAL_SERVER_ERROR;
const FORBIDDEN: StatusCode = StatusCode::FORBIDDEN;
const BAD: StatusCode = StatusCode::BAD_REQUEST;

pub struct HelpCenter<'a> {
    pub db: &'a Database,
    pub config: Config,
    pub group: Option<&'a str>,
    pub kind: &'a str,
    pub actor: &'a str,
    pub messages: &'a Cache,
    pub accept: &'a str,
    pub telemetry: Option<(&'a Client, bool)>,
}
pub(super) struct Scope {
    pub language: (&'static str, &'static str),
    pub key: String,
}

fn slug(value: &str) -> String {
    let mut result = String::new();
    let mut gap = false;
    for ch in value.chars().flat_map(char::to_lowercase) {
        if ch.is_ascii_alphanumeric() {
            if gap && !result.is_empty() {
                result.push('-')
            }
            result.push(ch);
            gap = false;
        } else {
            gap = true
        }
    }
    result
}

fn sections(items: Vec<Option<HelpCenterSection>>, kind: &str) -> Vec<Document> {
    let (name, default_icon) = help::document_defaults(kind);
    let mut ids = HashMap::<String, usize>::with_capacity(items.len());
    let mut sections = Vec::with_capacity(items.len());
    for (index, item) in items.into_iter().enumerate() {
        let s = item.unwrap_or_default();
        let title = if s.title.trim().is_empty() {
            format!("{name} section {}", index + 1)
        } else {
            s.title.trim().to_owned()
        };
        let mut base = slug(&s.id);
        if base.is_empty() {
            base = slug(&title)
        }
        if base.is_empty() {
            base = format!("section-{}", index + 1)
        }
        let mut id = base.clone();
        while ids.contains_key(&id) {
            let suffix = ids.get_mut(&base).unwrap();
            *suffix += 1;
            id = format!("{base}-{suffix}");
        }
        ids.insert(id.clone(), 1);
        let html = clean_help_html(&s.content_html);
        if html.is_empty() {
            continue;
        }
        let icon = if s.icon.trim().is_empty() {
            default_icon
        } else {
            s.icon.trim()
        };
        let images = help::image_urls(s.image_urls.iter().map(String::as_str));
        sections.push(doc!{"id":&id,"title":title,"icon":icon,"blurb":s.blurb.trim(),"contentHtml":html,"imageUrls":images,
 "panelSpan":help::span(s.panel_span.trim(),&id),"guideStepId":(kind=="explanation").then(||s.guide_step_id.trim()),"optional":kind=="privacy"&&s.optional.unwrap_or_default()});
    }
    sections
}

pub(super) fn id_of(row: &Document) -> String {
    row.get_object_id("_id")
        .map(|v| v.to_hex())
        .unwrap_or_else(|_| row.get_str("_id").unwrap_or_default().into())
}

impl HelpCenter<'_> {
    fn scope(&self, lang: &str, context: &str) -> Scope {
        Scope {
            language: self.config.language(lang, ""),
            key: if self.kind == "explanation" {
                context.trim().into()
            } else {
                String::new()
            },
        }
    }
    pub(super) fn matching(&self, v: &Scope) -> Document {
        let mut filter =
            doc! {"baseGroupId":self.group,"documentType":self.kind,"lang":v.language.0};
        if !v.key.is_empty() {
            filter.insert("contextKey", &v.key);
        }
        filter
    }
    async fn editable(&self, context: &str, source: &str) -> Result<(), StatusCode> {
        // A reserved screen stays read-only across all workspaces and languages.
        let mut clauses = Vec::new();
        if !context.is_empty() {
            clauses.push(doc! {"documentType":"explanation","contextKey":context})
        }
        if !source.is_empty() {
            clauses.push(doc! {"_id":mongo_id::value(source)})
        }
        if !clauses.is_empty()
            && self
                .db
                .collection::<Document>(REVISIONS)
                .find_one(doc! {"isSystem":true,"$or":clauses})
                .projection(doc! {"_id":1})
                .await
                .map_err(|_| STORAGE)?
                .is_some()
        {
            return Err(FORBIDDEN);
        }
        Ok(())
    }
    async fn create(&self, request: RevisionSave, v: &Scope) -> Result<(String, i32), StatusCode> {
        let c = self.db.collection::<Document>(REVISIONS);
        let filter = self.matching(v);
        let now = iso(OffsetDateTime::now_utc());
        let text = |v: Option<String>| v.unwrap_or_default().trim().to_owned();
        let title = text(request.title);
        let id = ObjectId::new();
        let mut row = doc! {"_id":id,"documentType":self.kind,"lang":v.language.0,"languageLabel":v.language.1,"contextKey":&v.key,"baseGroupId":self.group,
        "active":false,"isSystem":false,"summary":text(request.summary),"description":text(request.description),
        "headerColor":help::header_color(request.header_color.as_deref().unwrap_or_default()),"presentation":help::presentation(self.kind,request.presentation.as_deref().unwrap_or_default()),
        "createdDate":&now,"createdUser":self.actor,"updatedDate":&now,"updatedUser":self.actor,
        "sections":sections(request.sections.unwrap_or_default(),self.kind)};
        for _ in 0..5 {
            let version = c
                .find_one(filter.clone())
                .sort(doc! {"version":-1})
                .projection(doc! {"_id":0,"version":1})
                .await
                .map_err(|_| STORAGE)?
                .and_then(|row| row.get_i32("version").ok())
                .unwrap_or_default()
                .max(0)
                .checked_add(1)
                .ok_or(STORAGE)?;
            row.insert("version", version);
            if title.is_empty() {
                row.insert(
                    "title",
                    format!(
                        "{} revision v{version}",
                        help::document_defaults(self.kind).0
                    ),
                );
            } else {
                row.insert("title", &title);
            }
            match c.insert_one(&row).await {
                Ok(_) => return Ok((id.to_hex(), version)),
                Err(e) if duplicate_key(&e) => continue,
                Err(_) => return Err(STORAGE),
            }
        }
        Err(STORAGE)
    }

    pub async fn execute(
        mut self,
        action: &str,
        id: &str,
        q: RevisionSave,
    ) -> Result<Value, StatusCode> {
        if self.kind == "privacy" {
            self.group = None;
        }
        let c = self.db.collection::<Document>(REVISIONS);
        let mut v = self.scope(
            q.lang.as_deref().unwrap_or_default(),
            q.context_key.as_deref().unwrap_or_default(),
        );
        let source = if action == "create" {
            q.base_revision_id
                .as_deref()
                .unwrap_or_default()
                .trim()
                .to_owned()
        } else {
            String::new()
        };
        let mut target = id.trim().to_owned();
        let mut active = false;
        let mut version = 0;
        if matches!(action, "activate" | "delete") {
            let row=c.find_one(doc!{"_id":mongo_id::value(&target),"baseGroupId":self.group,"documentType":self.kind})
 .projection(doc!{"version":1,"lang":1,"contextKey":1,"active":1,"isSystem":1}).await.map_err(|_|STORAGE)?.ok_or(StatusCode::NOT_FOUND)?;
            if row.get_bool("isSystem") == Ok(true) {
                return Err(FORBIDDEN);
            }
            target = id_of(&row);
            version = row.get_i32("version").unwrap_or_default();
            active = row.get_bool("active").unwrap_or_default();
            v = self.scope(
                row.get_str("lang").unwrap_or_default(),
                row.get_str("contextKey").unwrap_or_default(),
            );
        }
        if action == "create" && self.kind == "explanation" && v.key.is_empty() {
            return Err(BAD);
        }
        self.editable(&v.key, &source).await?;
        let fields = help::guide_field_dtos(self.db, &v.key)
            .await
            .map_err(|_| STORAGE)?;
        if action == "create" && !v.key.is_empty() && fields.as_array().is_none_or(|a| a.is_empty())
        {
            return Err(BAD);
        }
        if !action.is_empty() {
            let mut filter = self.matching(&v);
            filter.insert("isSystem", doc! {"$ne":true});
            let event = match action {
                "create" => {
                    (target, version) = self.create(q, &v).await?;
                    "content.revision.saved"
                }
                "activate" => {
                    let id = mongo_id::value(&target);
                    filter.insert("$or", vec![doc! {"active":true}, doc! {"_id":&id}]);
                    c.update_many(filter,vec![doc!{"$set":{"active":{"$eq":["$_id",{"$literal":id}]},"languageLabel":v.language.1,"contextKey":{"$literal":&v.key}}}]).await.map_err(|_|STORAGE)?;
                    "content.revision.activated"
                }
                "delete" => {
                    filter.insert("_id", mongo_id::value(&target));
                    if c.delete_one(filter.clone())
                        .await
                        .map_err(|_| STORAGE)?
                        .deleted_count
                        == 0
                    {
                        return Err(StatusCode::NOT_FOUND);
                    }
                    if active {
                        filter.remove("_id");
                        c.find_one_and_update(filter,doc!{"$set":{"active":true,"contextKey":&v.key,"languageLabel":v.language.1}}).sort(doc!{"version":-1}).projection(doc!{"_id":1}).await.map_err(|_|STORAGE)?;
                    }
                    "content.revision.deleted"
                }
                _ => return Err(BAD),
            };
            let key = if source.is_empty() {
                format!("admin.help.audit.{action}")
            } else {
                "admin.help.audit.create.from".into()
            };
            let message = self
                .messages
                .messages(self.accept)
                .await
                .snapshot()
                .request_message(self.accept, &key)
                .unwrap_or_default()
                .replace("{{version}}", &version.to_string())
                .replace("{{source}}", &source);
            self.db.collection::<Document>(AUDIT).insert_one(doc!{"baseGroupId":self.group,"documentType":self.kind,"lang":v.language.0,"languageLabel":v.language.1,"revisionId":&target,"version":version,"action":action,"createdDate":iso(OffsetDateTime::now_utc()),"actorUserId":self.actor,"message":message}).await.map_err(|_|STORAGE)?;
            if let Some((redis, demo)) = self.telemetry {
                admin_telemetry::record(
                    redis,
                    demo,
                    self.group,
                    AdminTelemetryEvent {
                        event_key: event.into(),
                        domain: "content".into(),
                        entity_id: target,
                        actor_user_id: self.actor.into(),
                        ..Default::default()
                    },
                )
                .await;
            }
        }
        self.state(&v, fields).await
    }
}
