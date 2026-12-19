use super::super::{
    mapper::idea_post::idea_post,
    repository::landing_articles::{ArticleCursor, admin_articles, landing_articles},
};
use axum::http::StatusCode;
use base64::{
    Engine,
    engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD},
};
use mongodb::{Database, bson::Document};
use myscoutee_base::domain::help::Config;
use serde_json::{Value, json};
const BAD: StatusCode = StatusCode::BAD_REQUEST;
const STORAGE: StatusCode = StatusCode::INTERNAL_SERVER_ERROR;

pub struct IdeaPosts<'a> {
    pub db: &'a Database,
    pub languages: Config,
    pub group: Option<&'a str>,
}
fn status(value: &str) -> &'static str {
    match value.trim().to_ascii_lowercase().as_str() {
        "featured" => "featured",
        "published" => "published",
        "draft" | "drafts" => "drafts",
        "trash" | "trashed" => "trashed",
        _ => "all",
    }
}
impl IdeaPosts<'_> {
    fn articles(&self, rows: &[Document]) -> Vec<Value> {
        rows.iter().map(|r| idea_post(r, self.languages)).collect()
    }

    pub async fn public(
        &self,
        lang: &str,
        raw: &str,
        page: i32,
        size: i32,
        preview: bool,
    ) -> Result<Value, StatusCode> {
        let raw = raw.trim();
        let cursor = if raw.is_empty() {
            None
        } else {
            let encoding = if raw.ends_with('=') {
                URL_SAFE
            } else {
                URL_SAFE_NO_PAD
            };
            let bytes = encoding.decode(raw).map_err(|_| BAD)?;
            let decoded = std::str::from_utf8(&bytes).map_err(|_| BAD)?;
            let mut parts = decoded.split('\n');
            let (language, _) = self
                .languages
                .supported_language(parts.next().ok_or(BAD)?)
                .ok_or(BAD)?;
            let submitted_at_iso = parts.next().ok_or(BAD)?.trim();
            let id = parts.next().ok_or(BAD)?.trim();
            if parts.next().is_some()
                || language != lang && language != "en"
                || id.is_empty()
                || submitted_at_iso.is_empty()
            {
                return Err(BAD);
            }
            Some(ArticleCursor {
                lang: language.into(),
                status: String::new(),
                id: id.into(),
                submitted_at_iso: submitted_at_iso.into(),
            })
        };
        let size = size.clamp(1, 50);
        let mut effective = cursor.as_ref().map(|c| c.lang.as_str()).unwrap_or(lang);
        let (mut rows, mut total) = landing_articles(
            self.db,
            effective,
            self.group,
            preview,
            cursor.as_ref(),
            page,
            size,
        )
        .await
        .map_err(|_| STORAGE)?;
        if total == 0 && cursor.is_none() && effective != "en" {
            effective = "en";
            (rows, total) =
                landing_articles(self.db, effective, self.group, preview, None, page, size)
                    .await
                    .map_err(|_| STORAGE)?;
        }
        let more = !preview && rows.len() > size as usize;
        if more {
            rows.truncate(size as usize)
        }
        let records = self.articles(&rows);
        let mut value = json!({"total":total.min(i32::MAX as u64),"nextCursor":null});
        if more && let Some(last) = records.last() {
            let date = last["submittedAtIso"].as_str().unwrap_or_default();
            let id = last["id"].as_str().unwrap_or_default();
            value["nextCursor"] =
                Value::String(URL_SAFE_NO_PAD.encode(format!("{effective}\n{date}\n{id}")));
        }
        value["records"] = Value::Array(records);
        Ok(value)
    }

    pub async fn admin(
        &self,
        lang: &str,
        bucket: &str,
        raw: &str,
        page_size: Option<i32>,
    ) -> Result<Value, StatusCode> {
        let (language, _) = self.languages.language(lang, "");
        let bucket = status(bucket);
        let size = page_size.map(|n| n.clamp(1, 50)).unwrap_or_default();
        let cursor = if size == 0 || raw.trim().is_empty() {
            None
        } else {
            let mut cursor: ArticleCursor = serde_json::from_str(raw).map_err(|_| BAD)?;
            cursor.id = cursor.id.trim().into();
            cursor.submitted_at_iso = cursor.submitted_at_iso.trim().into();
            if cursor.lang.trim() != language
                || status(&cursor.status) != bucket
                || cursor.id.is_empty()
                || cursor.submitted_at_iso.is_empty()
            {
                return Err(BAD);
            }
            Some(cursor)
        };
        let (mut rows, counts) =
            admin_articles(self.db, language, bucket, self.group, cursor.as_ref(), size)
                .await
                .map_err(|_| STORAGE)?;
        if size == 0 {
            return Ok(Value::Array(self.articles(&rows)));
        }
        let more = rows.len() > size as usize;
        if more {
            rows.truncate(size as usize)
        }
        let records = self.articles(&rows);
        let mut value = json!({"total":counts.get(bucket),"nextCursor":null,"counts":counts});
        if more && let Some(last) = records.last() {
            let cursor = ArticleCursor {
                lang: language.into(),
                status: bucket.into(),
                submitted_at_iso: last["submittedAtIso"].as_str().unwrap_or_default().into(),
                id: last["id"].as_str().unwrap_or_default().into(),
            };
            value["nextCursor"] =
                Value::String(serde_json::to_string(&cursor).map_err(|_| STORAGE)?);
        }
        value["records"] = Value::Array(records);
        Ok(value)
    }
}
