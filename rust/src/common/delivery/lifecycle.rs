use futures_util::TryStreamExt;
use mongodb::{
    Database, IndexModel,
    bson::{Document, doc},
    error::Result,
    options::IndexOptions,
};
use myscoutee_base::common::changes::{Changes, Subscription};
use std::{sync::Arc, time::Duration};
use tokio::time::Instant;

pub async fn ensure_index(db: &Database, collection: &str) -> Result<()> {
    let records = db.collection::<Document>(collection);
    records
        .update_many(
            doc! {"version":{"$exists":false}},
            doc! {"$set":{"version":0_i64}},
        )
        .await?;
    records
        .create_index(
            IndexModel::builder()
                .keys(doc! {"lifecycleWork.id":1})
                .options(IndexOptions::builder().sparse(true).build())
                .build(),
        )
        .await?;
    Ok(())
}

// A concurrent retry may have acknowledged this exact delivery already.
pub async fn complete(db: &Database, collection: &str, row: &Document, key: &str) -> Result<()> {
    db.collection::<Document>(collection)
        .update_one(
            doc! {"_id":row.get("_id"),"lifecycleWork.id":key},
            doc! {"$pull":{"lifecycleWork":{"id":key}},"$inc":{"version":1_i64}},
        )
        .await?;
    Ok(())
}

pub fn watch<F, Fut>(
    stream: &Changes,
    db: Database,
    name: &'static str,
    collection: &'static str,
    recover: F,
) where
    F: Fn(Database) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<Option<Instant>>> + Send + 'static,
{
    stream.watch(Subscription {
        name,
        collections: vec![collection],
        fields: vec!["lifecycleWork"],
        before_wakeup: None,
        disconnect: None,
        run: Arc::new(move || Box::pin(recover(db.clone()))),
    });
}
pub async fn recover<F, Fut>(
    db: &Database,
    collection: &str,
    projection: Document,
    deliver: F,
) -> Result<Option<Instant>>
where
    F: Fn(Document) -> Fut,
    Fut: Future<Output = Result<()>>,
{
    let records = db.collection::<Document>(collection);
    let pending = doc! {"lifecycleWork.0":{"$exists":true}};
    let mut rows = records
        .find(pending.clone())
        .projection(projection)
        .limit(20)
        .await?;
    let mut found = false;
    while let Some(row) = rows.try_next().await? {
        found = true;
        if deliver(row).await.is_err() {
            eprintln!("{collection} delivery remains pending");
        }
    }
    if found
        && records
            .find_one(pending)
            .projection(doc! {"_id":1})
            .await?
            .is_some()
    {
        return Ok(Some(Instant::now() + Duration::from_secs(10)));
    }
    Ok(None)
}

pub fn next_version(row: &Document) -> i64 {
    row.get_i64("version")
        .or_else(|_| row.get_i32("version").map(i64::from))
        .unwrap_or(-1)
        + 1
}
