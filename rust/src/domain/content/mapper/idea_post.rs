use mongodb::bson::{Bson, Document};
use myscoutee_base::{common::distinct_ids, domain::help::Config};
use serde_json::{Value, json};
pub fn content_key(id: &str) -> &str {
    let id = id.trim();
    ["-hu", "-de", "-es"]
        .iter()
        .find_map(|s| id.strip_suffix(s))
        .unwrap_or(id)
}
pub fn idea_post(row: &Document, config: Config) -> Value {
    let text = |k: &str| row.get_str(k).unwrap_or_default().trim();
    let oid = row.get_object_id("_id").ok().map(|oid| oid.to_hex());
    let id = oid.as_deref().unwrap_or_else(|| text("_id"));
    let default = |s: &str, fallback: &str| {
        if text(s).is_empty() {
            fallback.to_owned()
        } else {
            text(s).to_owned()
        }
    };
    let (lang, label) = config.language(text("lang"), "");
    let urls = distinct_ids(
        row.get_array("imageUrls")
            .into_iter()
            .flatten()
            .filter_map(Bson::as_str),
    );
    json!({"id":id,"contentKey":default("contentKey",content_key(id)),"lang":lang,"languageLabel":label,"title":default("title","Untitled idea"),
 "excerpt":text("excerpt"),"contentHtml":text("contentHtml"),"imageUrl":text("imageUrl"),"imageUrls":urls,
 "featured":row.get_bool("featured")==Ok(true),"published":row.get_bool("published")!=Ok(false),"trashed":row.get_bool("trashed")==Ok(true),
 "trashedAtIso":text("trashedAtIso"),"trashedByUserId":text("trashedByUserId"),"submittedAtIso":text("submittedAtIso"),
 "createdAtIso":text("createdDate"),"createdByUserId":text("createdUser"),"updatedAtIso":text("updatedDate"),"updatedByUserId":text("updatedUser"),
 "imageDetails":row.get("imageDetails"),"workspaceGroupId":row.get("workspaceGroupId")})
}
