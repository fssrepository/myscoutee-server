use futures_util::future::BoxFuture;
use mongodb::{
    Database,
    bson::{Document, doc},
};
use myscoutee_base::common::bootstrap::Error;

pub async fn parameters(
    db: &Database,
    group: Option<&str>,
    section: &str,
) -> Result<Document, Error> {
    let key = group.unwrap_or("default");
    for filter in [doc! {"key":key,"active":true}, doc! {"key":key}] {
        if let Some(cfg) = db
            .collection::<Document>("affinityConfigs")
            .find_one(filter)
            .sort(doc! {"version":-1})
            .projection(doc! {section:1})
            .await?
        {
            return Ok(cfg.get_document(section).cloned().unwrap_or_default());
        }
    }
    Ok(Document::new())
}

pub fn notifications<'a>(
    db: &'a Database,
    group: Option<&'a str>,
) -> BoxFuture<'a, Result<Document, Error>> {
    Box::pin(parameters(db, group, "notifications"))
}
