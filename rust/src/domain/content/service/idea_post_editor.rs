use super::super::{
    dto::idea_post_dtos::IdeaPostSave,
    mapper::idea_post::{content_key, idea_post},
    repository::landing_articles::IDEAS,
};
use super::{idea_html::clean_html, idea_posts::IdeaPosts};
use axum::http::StatusCode;
use mongodb::{
    bson::{self, Bson, Document, doc, oid::ObjectId},
    options::ReturnDocument,
};
use myscoutee_base::{
    common::{iso, mongo_id, parse_exact_instant},
    domain::media::{
        S3Store, Storage, managed_image_set_group_key, normalize_image_details, storage_segment,
    },
};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use time::OffsetDateTime;
const STORAGE: StatusCode = StatusCode::INTERNAL_SERVER_ERROR;
const BAD: StatusCode = StatusCode::BAD_REQUEST;

fn images<'a>(primary: Option<&'a str>, urls: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut seen = HashSet::new();
    primary
        .into_iter()
        .chain(urls)
        .map(str::trim)
        .filter(|v| !v.is_empty() && seen.insert(*v))
        .take(24)
        .map(str::to_owned)
        .collect()
}
fn owns_article_upload(group: &str, owner: &str, demo: bool) -> bool {
    let path = if demo {
        group.strip_prefix("public/demo/").unwrap_or_default()
    } else {
        group.strip_prefix("private/").unwrap_or(group)
    };
    !owner.is_empty()
        && path
            .strip_prefix("images/")
            .and_then(|path| path.strip_prefix(owner))
            .and_then(|path| path.strip_prefix("/image/"))
            .is_some_and(|id| !id.is_empty() && !id.contains('/'))
}

fn removed_images(
    row: &Document,
    urls: &[String],
    removed: &[Option<String>],
) -> BTreeMap<String, String> {
    let keep: HashSet<_> = urls
        .iter()
        .filter_map(|s| managed_image_set_group_key(s))
        .collect();
    let old = images(
        row.get_str("imageUrl").ok(),
        row.get_array("imageUrls")
            .into_iter()
            .flatten()
            .filter_map(Bson::as_str),
    );
    let mut deleted = BTreeMap::new();
    for url in old.iter().chain(removed.iter().flatten()) {
        if let Some(key) = managed_image_set_group_key(url)
            && !keep.contains(&key)
        {
            deleted.entry(key).or_insert_with(|| url.to_owned());
        }
    }
    deleted
}

fn excerpt(value: &str) -> String {
    let normalized = value.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut units = 0;
    let mut end = 0;
    for (i, c) in normalized.char_indices() {
        units += c.len_utf16();
        if units > 180 {
            return format!("{}…", normalized[..end].trim_end());
        }
        if units <= 179 {
            end = i + c.len_utf8();
        }
    }
    normalized
}
fn trimmed(value: Option<&str>) -> &str {
    value.unwrap_or_default().trim()
}

impl IdeaPosts<'_> {
    pub async fn save(
        &self,
        q: IdeaPostSave,
        actor: &str,
        store: Option<&S3Store>,
        demo: bool,
    ) -> Result<Value, StatusCode> {
        let c = self.db.collection::<Document>(IDEAS);
        let id = trimmed(q.id.as_deref());
        let key = trimmed(q.content_key.as_deref());
        let (lang, label) = self.languages.language(trimmed(q.lang.as_deref()), "");
        let previous = if !id.is_empty() {
            c.find_one(doc! {"_id":mongo_id::value(id)})
                .await
                .map_err(|_| STORAGE)?
        } else if !key.is_empty() {
            c.find_one(doc! {"contentKey":key,"lang":lang,"workspaceGroupId":self.group})
                .await
                .map_err(|_| STORAGE)?
        } else {
            None
        };
        let exists = previous.is_some();
        let mut row = previous.unwrap_or_default();
        if exists && row.get_str("workspaceGroupId").ok() != self.group {
            return Err(StatusCode::FORBIDDEN);
        }
        let now = OffsetDateTime::now_utc();
        let stamp = iso(now);
        let stored_key = trimmed(row.get_str("contentKey").ok());
        let resolved = if !key.is_empty() {
            key.to_owned()
        } else if !stored_key.is_empty() {
            stored_key.to_owned()
        } else {
            let base = content_key(if id.is_empty() {
                row.get_str("_id").unwrap_or_default()
            } else {
                id
            });
            if base.is_empty() {
                format!("idea-{}", now.unix_timestamp_nanos() / 1000000)
            } else {
                base.into()
            }
        };
        if !exists {
            row.insert(
                "_id",
                if id.is_empty() {
                    Bson::ObjectId(ObjectId::new())
                } else {
                    mongo_id::value(id)
                },
            );
        }
        if trimmed(row.get_str("createdDate").ok()).is_empty() {
            row.insert("createdDate", &stamp);
            row.insert("createdUser", actor);
        }
        let urls = images(
            q.image_url.as_deref(),
            q.image_urls.iter().flatten().filter_map(Option::as_deref),
        );
        let removed = removed_images(
            &row,
            &urls,
            q.removed_image_urls.as_deref().unwrap_or_default(),
        );
        let html = q.content_html.unwrap_or_default();
        let same = removed.is_empty() && Some(html.as_str()) == row.get_str("contentHtml").ok();
        let summary = trimmed(q.excerpt.as_deref());
        let (clean, plain) = if !same || summary.is_empty() {
            clean_html(&html, &removed)
        } else {
            (String::new(), String::new())
        };
        let details = match q.image_details {
            Some(d) => d,
            None if !urls.is_empty() => match row.remove("imageDetails") {
                Some(Bson::Document(d)) => bson::from_document(d).map_err(|_| STORAGE)?,
                _ => BTreeMap::new(),
            },
            None => BTreeMap::new(),
        };
        let details = normalize_image_details(&details, &urls).map_err(|_| BAD)?;
        let raw = trimmed(q.submitted_at_iso.as_deref());
        let submitted = if raw.is_empty() {
            row.get_str("submittedAtIso")
                .ok()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .unwrap_or(&stamp)
                .to_owned()
        } else {
            parse_exact_instant(raw)
                .map(iso)
                .unwrap_or_else(|| raw.to_owned())
        };
        let title = trimmed(q.title.as_deref());
        row.insert(
            "imageUrl",
            urls.first().map(String::as_str).unwrap_or_default(),
        );
        row.insert("imageUrls", urls);
        row.insert(
            "imageDetails",
            bson::to_document(&details).map_err(|_| BAD)?,
        );
        row.insert(
            "title",
            if title.is_empty() {
                "Untitled idea"
            } else {
                title
            },
        );
        row.insert("contentHtml", if same { html } else { clean });
        row.insert(
            "excerpt",
            excerpt(if summary.is_empty() { &plain } else { summary }),
        );
        row.insert("contentKey", resolved);
        row.insert("lang", lang);
        row.insert("languageLabel", label);
        row.insert("submittedAtIso", submitted);
        row.insert("workspaceGroupId", self.group);
        row.insert("featured", q.featured.unwrap_or_default());
        row.insert("published", q.published.unwrap_or(true));
        row.insert("trashed", false);
        row.insert("trashedAtIso", Bson::Null);
        row.insert("trashedByUserId", Bson::Null);
        row.insert("updatedDate", stamp);
        row.insert("updatedUser", actor);
        if exists {
            if c.replace_one(
                doc! {"_id":row.get("_id"),"workspaceGroupId":self.group},
                &row,
            )
            .await
            .map_err(|_| STORAGE)?
            .matched_count
                == 0
            {
                return Err(STORAGE);
            }
        } else {
            c.insert_one(&row).await.map_err(|_| STORAGE)?;
        }
        if !removed.is_empty()
            && let Some(store) = store
        {
            let storage = Storage {
                store,
                demo,
                operator: true,
            };
            let owner = storage_segment(actor);
            for (group, reference) in &removed {
                if !owns_article_upload(group, &owner, demo) {
                    continue;
                }
                storage.delete(reference).await.map_err(|_| STORAGE)?;
            }
        }
        Ok(idea_post(&row, self.languages))
    }

    pub async fn trash(&self, id: &str, actor: &str, trash: bool) -> Result<Value, StatusCode> {
        let id = id.trim();
        if id.is_empty() {
            return Err(BAD);
        }
        let c = self.db.collection::<Document>(IDEAS);
        let now = iso(OffsetDateTime::now_utc());
        let values = doc! {"updatedDate":&now,"updatedUser":actor,"featured":false,"published":false,"trashed":trash,"trashedAtIso":trash.then_some(&now),"trashedByUserId":trash.then_some(actor)};
        let row = c
            .find_one_and_update(
                doc! {"_id":mongo_id::value(id),"workspaceGroupId":self.group},
                doc! {"$set":values},
            )
            .return_document(ReturnDocument::After)
            .await
            .map_err(|_| STORAGE)?;
        if let Some(row) = row {
            return Ok(idea_post(&row, self.languages));
        }
        if c.find_one(doc! {"_id":mongo_id::value(id)})
            .projection(doc! {"_id":1})
            .await
            .map_err(|_| STORAGE)?
            .is_some()
        {
            Err(StatusCode::FORBIDDEN)
        } else {
            Err(StatusCode::NOT_FOUND)
        }
    }
}

#[test]
fn delete_only_editor_uploads_in_current_store() {
    for (group, demo) in [
        ("private/images/editor/image/set", false),
        ("images/editor/image/set", false),
        ("public/demo/images/editor/image/set", true),
    ] {
        assert!(owns_article_upload(group, "editor", demo));
        assert!(!owns_article_upload(group, "edit", demo));
        assert!(!owns_article_upload(group, "editor", !demo));
    }
    assert!(!owns_article_upload(
        "public/branding/images/editor/image/set",
        "editor",
        false
    ));
}
