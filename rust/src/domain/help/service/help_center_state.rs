use super::help_center::{AUDIT, HelpCenter, REVISIONS, STORAGE, Scope, id_of};
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::bson::{Document, doc};
use myscoutee_base::{common::mongo_id, domain::help};
use serde_json::{Value, json};
use std::collections::HashSet;

impl HelpCenter<'_> {
    pub(super) async fn state(&self, v: &Scope, fields: Value) -> Result<Value, StatusCode> {
        let mut filter = self.matching(v);
        filter.insert("isSystem", doc! {"$ne":true});
        let mut rows = self
            .db
            .collection::<Document>(REVISIONS)
            .find(filter)
            .sort(doc! {"version":-1})
            .await
            .map_err(|_| STORAGE)?;
        let mut list = Vec::new();
        let mut active = Value::Null;
        while let Some(row) = rows.try_next().await.map_err(|_| STORAGE)? {
            let key = if self.kind == "explanation" {
                row.get_str("contextKey").unwrap_or_default().trim()
            } else {
                ""
            };
            let revision = help::project(&row, self.kind, v.language, key);
            if active.is_null() && row.get_bool("active") == Ok(true) {
                active = revision.clone()
            }
            list.push(revision);
        }
        // History includes other screens of this type, but excludes system revisions.
        let records: Vec<_> = self
            .db
            .collection::<Document>(AUDIT)
            .find(doc! {"baseGroupId":self.group,"documentType":self.kind,"lang":v.language.0})
            .sort(doc! {"createdDate":-1})
            .await
            .map_err(|_| STORAGE)?
            .try_collect()
            .await
            .map_err(|_| STORAGE)?;
        let mut hidden = HashSet::new();
        if !records.is_empty() {
            let mut unknown: HashSet<_> = records
                .iter()
                .filter_map(|row| row.get_str("revisionId").ok())
                .collect();
            for item in &list {
                if let Some(id) = item["id"].as_str() {
                    unknown.remove(id);
                }
            }
            if !unknown.is_empty() {
                let ids: Vec<_> = unknown.into_iter().map(mongo_id::value).collect();
                let mut rows = self
                    .db
                    .collection::<Document>(REVISIONS)
                    .find(doc! {"baseGroupId":self.group,"isSystem":true,"_id":{"$in":ids}})
                    .projection(doc! {"_id":1})
                    .await
                    .map_err(|_| STORAGE)?;
                while let Some(row) = rows.try_next().await.map_err(|_| STORAGE)? {
                    hidden.insert(id_of(&row));
                }
            }
        }
        let mut trail = Vec::with_capacity(records.len());
        for row in records {
            let text = |key: &str| row.get_str(key).unwrap_or_default().trim();
            if hidden.contains(text("revisionId")) {
                continue;
            }
            trail.push(json!({"id":id_of(&row),"documentKind":self.kind,"lang":v.language.0,"languageLabel":v.language.1,"revisionId":text("revisionId"),"version":row.get_i32("version").unwrap_or_default(),
 "action":text("action"),"actorUserId":text("actorUserId"),"createdAtIso":text("createdDate"),"message":text("message")}));
        }
        let mut result = json!({"availableLanguages":[]});
        result["revisions"] = Value::Array(list);
        result["activeRevision"] = active;
        result["auditTrail"] = Value::Array(trail);
        result["guideFields"] = fields;
        Ok(result)
    }
}
