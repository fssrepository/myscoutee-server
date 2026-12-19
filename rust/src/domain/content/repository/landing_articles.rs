use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
    error::Result,
};
use myscoutee_base::{common::mongo_id, domain::accounts::count};
use serde::{Deserialize, Serialize};
pub const IDEAS: &str = "ideaPosts";
#[derive(Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct ArticleCursor {
    pub lang: String,
    pub status: String,
    pub submitted_at_iso: String,
    pub id: String,
}

async fn article_rows(
    db: &Database,
    mut filter: Document,
    cursor: Option<&ArticleCursor>,
    offset: u64,
    limit: i64,
) -> Result<Vec<Document>> {
    let mut sort = doc! {"submittedAtIso":-1};
    if limit > 0 {
        sort.insert("_id", -1);
    }
    if let Some(after) = cursor {
        filter.insert("$or",vec![doc!{"submittedAtIso":{"$lt":&after.submitted_at_iso}},doc!{"submittedAtIso":&after.submitted_at_iso,"_id":{"$lt":mongo_id::value(&after.id)}}]);
    }
    let collection = db.collection::<Document>(IDEAS);
    let mut request = collection.find(filter).sort(sort);
    // Legacy page-number requests do not provide a sort key.
    if cursor.is_none() && offset > 0 {
        request = request.skip(offset);
    }
    if limit > 0 {
        request = request.limit(limit);
    }
    request.await?.try_collect().await
}

pub async fn landing_articles(
    db: &Database,
    lang: &str,
    group: Option<&str>,
    preview: bool,
    cursor: Option<&ArticleCursor>,
    page: i32,
    size: i32,
) -> Result<(Vec<Document>, u64)> {
    let mut filter =
        doc! {"lang":lang,"workspaceGroupId":group,"published":true,"trashed":{"$ne":true}};
    for key in ["title", "contentHtml", "submittedAtIso"] {
        filter.insert(key, doc! {"$regex":r"\S"});
    }
    let total = db
        .collection::<Document>(IDEAS)
        .count_documents(filter.clone())
        .await?;
    if total == 0 {
        return Ok((vec![], 0));
    }
    let (offset, limit) = if preview {
        filter.insert("featured", true);
        (0, 8)
    } else {
        (page.max(0) as u64 * size as u64, i64::from(size) + 1)
    };
    if cursor.is_none() && offset >= total {
        return Ok((vec![], total));
    }
    Ok((
        article_rows(db, filter, cursor, offset, limit).await?,
        total,
    ))
}
pub async fn slides(db: &Database, group: Option<&str>) -> Result<Vec<Document>> {
    let mut rows=db.collection::<Document>("landingSlides").find(doc!{"workspaceGroupId":group}).sort(doc!{"index":1})
 .projection(doc!{"_id":1,"index":1,"titleKey":1,"title":1,"messageKey":1,"message":1,"imageUrl":1,"tone":1,"sliceX":1,"sliceY":1}).await?;
    let mut out = vec![];
    while let Some(mut item) = rows.try_next().await? {
        let id = item.remove("_id").unwrap_or(Bson::Null);
        item.insert(
            "id",
            match id {
                Bson::ObjectId(oid) => Bson::String(oid.to_hex()),
                v => v,
            },
        );
        out.push(item);
    }
    Ok(out)
}

async fn admin_counts(db: &Database, filter: &Document) -> Result<Document> {
    let mut rows=db.collection::<Document>(IDEAS).aggregate([
  doc!{"$match":filter},
  doc!{"$group":{"_id":{"trashed":"$trashed","published":"$published","featured":"$featured"},"n":{"$sum":1}}},
 ]).await?;
    let mut counts =
        doc! {"all":0i64,"featured":0i64,"published":0i64,"drafts":0i64,"trashed":0i64};
    while let Some(row) = rows.try_next().await? {
        let Ok(flags) = row.get_document("_id") else {
            continue;
        };
        let n = count(&row, "n");
        let mut add = |k: &str| {
            counts.insert(k, count(&counts, k) + n);
        };
        if flags.get_bool("trashed") == Ok(true) {
            add("trashed");
            continue;
        }
        add("all");
        if flags.get_bool("featured") == Ok(true) {
            add("featured");
        }
        add(if flags.get_bool("published") == Ok(false) {
            "drafts"
        } else {
            "published"
        });
    }
    Ok(counts)
}

pub async fn admin_articles(
    db: &Database,
    lang: &str,
    status: &str,
    group: Option<&str>,
    cursor: Option<&ArticleCursor>,
    size: i32,
) -> Result<(Vec<Document>, Document)> {
    let mut filter = doc! {"lang":lang,"workspaceGroupId":group};
    if size == 0 {
        return Ok((article_rows(db, filter, None, 0, 0).await?, Document::new()));
    }
    let counts = admin_counts(db, &filter).await?;
    if count(&counts, status) == 0 {
        return Ok((vec![], counts));
    }
    filter.insert("trashed", doc! {"$ne":true});
    match status {
        "featured" => {
            filter.insert("featured", true);
        }
        "published" => {
            filter.insert("published", doc! {"$ne":false});
        }
        "drafts" => {
            filter.insert("published", false);
        }
        "trashed" => {
            filter.insert("trashed", true);
        }
        _ => {}
    }
    Ok((
        article_rows(db, filter, cursor, 0, i64::from(size) + 1).await?,
        counts,
    ))
}
