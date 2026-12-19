use super::community_case_counter_work::ANNOUNCEMENTS;
use crate::domain::groups::api::base_groups::BASE_IDS;
use futures_util::TryStreamExt;
use mongodb::{
    bson::{Bson, Document, doc},
    error::{Error, Result},
};
use myscoutee_base::{
    common::changes::{Changes, Subscription},
    domain::{accounts::profile_strings, media::service::MediaDeletionProcessor},
};
use std::{collections::HashSet, sync::Arc, time::Duration};
use tokio::time::Instant;

pub fn watch(stream: &Changes, processor: MediaDeletionProcessor) {
    stream.watch(Subscription {
        name: "community-document-deletion",
        collections: vec![ANNOUNCEMENTS],
        fields: vec!["pendingDocumentDeletes"],
        disconnect: None,
        before_wakeup: None,
        run: Arc::new(move || {
            let processor = processor.clone();
            Box::pin(async move { drain(&processor).await })
        }),
    })
}
pub async fn drain(processor: &MediaDeletionProcessor) -> Result<Option<Instant>> {
    let db = &processor.db;
    let c = db.collection::<Document>(ANNOUNCEMENTS);
    let filter = doc! {"documentCleanupPending":true};
    let mut rows = c
        .find(filter.clone())
        .projection(doc! {"pendingDocumentDeletes":1})
        .limit(3)
        .await?;
    let mut ids = Vec::new();
    let mut refs = Vec::new();
    while let Some(row) = rows.try_next().await? {
        ids.push(
            row.get("_id")
                .cloned()
                .ok_or_else(|| Error::custom("missing announcement id"))?,
        );
        for url in profile_strings(&row, "pendingDocumentDeletes") {
            if refs.len() == 32 {
                break;
            }
            if !refs.contains(&url) {
                refs.push(url)
            }
        }
    }
    if ids.is_empty() {
        return Ok(None);
    }
    let mut selected = doc! {"_id":{"$in":ids}};
    if !refs.is_empty() {
        let mut retained = HashSet::new();
        for col in [ANNOUNCEMENTS, "campaigns"] {
            for value in db
                .collection::<Document>(col)
                .distinct("attachments.url", doc! {"attachments.url":{"$in":&refs}})
                .await?
            {
                if let Bson::String(url) = value {
                    retained.insert(url);
                }
            }
        }
        let removed = refs
            .iter()
            .filter(|v| !retained.contains(*v))
            .cloned()
            .collect::<Vec<_>>();
        if !removed.is_empty() {
            processor
                .enqueue(Some(BASE_IDS[1]), &removed)
                .await
                .map_err(|e| Error::custom(e.to_string()))?;
        }
        c.update_many(
            selected.clone(),
            doc! {"$pullAll":{"pendingDocumentDeletes":refs}},
        )
        .await?;
    }
    selected.insert("pendingDocumentDeletes.0", doc! {"$exists":false});
    c.update_many(
        selected,
        doc! {"$unset":{"documentCleanupPending":"","pendingDocumentDeletes":""}},
    )
    .await?;
    let pending = c.find_one(filter).projection(doc! {"_id":1}).await?;
    Ok(pending.map(|_| Instant::now() + Duration::from_secs(10)))
}
