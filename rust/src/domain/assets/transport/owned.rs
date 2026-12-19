use super::{PRIVACY, owner};
use axum::Router;
use futures_util::TryStreamExt;
use mongodb::bson::{Bson, Document, doc};
use myscoutee_base::{
    common::{
        bootstrap::{Databases, Error},
        transport::{Binding, PurgeIds, Receipt, bounded, purge_route},
    },
    domain::media::{S3Store, Storage},
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
pub const OWNERSHIP: Binding = Binding {
    name: "asset-ownership-reads",
    credential: "READ_TOKEN",
};
pub const BY_OWNER: &str = "/_internal/v1/assets/ownership/by-owner";
pub const MEDIA: &str = "/_internal/v1/assets/asset-privacy/purge-owned-media";
pub const RECORDS: &str = "/_internal/v1/assets/asset-privacy/delete-owned-records";
#[derive(Serialize, Deserialize)]
pub struct OwnerQuery {
    pub id: String,
}
#[derive(Deserialize)]
pub struct AssetId {
    #[serde(rename = "assetId")]
    pub id: Option<String>,
}
const FIELDS: &[&str] = &[
    "statusBeforeSuppression",
    "moderationStatus",
    "pricing",
    "policiesEnabled",
    "trashedAtIso",
    "imageUrl",
    "sourceLink",
    "workspaceGroupId",
    "id",
    "syncKey",
    "assetId",
    "type",
    "title",
    "subtitle",
    "city",
    "category",
    "capacityTotal",
    "quantity",
    "details",
    "routes",
    "policies",
    "visibility",
    "affinity",
    "boost",
    "createdDate",
    "createdUser",
    "updatedDate",
    "updatedUser",
    "status",
    "ownerUserId",
    "ownerReleasedAtIso",
    "requests",
    "version",
];
pub fn routes(db: &Databases) -> Result<Router, Error> {
    let store = S3Store::from_env()?.map(Arc::new);
    Ok(Router::new()
        .merge(purge_route(
            db,
            OWNERSHIP,
            BY_OWNER,
            |q: &OwnerQuery| !q.id.trim().is_empty() && bounded(&q.id, 512),
            |db, _, q| async move {
                let mut cursor = db
                    .collection::<Document>("assets")
                    .find(doc! {"ownerUserId":q.id})
                    .limit(4097)
                    .await?;
                let mut out = vec![];
                while let Some(mut row) = cursor.try_next().await? {
                    if out.len() >= 4096 {
                        return Err("too many assets".into());
                    }
                    let mut value = Document::new();
                    for &key in FIELDS {
                        value.insert(key, row.remove(key).unwrap_or(Bson::Null));
                    }
                    if let Some(id) = row.remove("_id") {
                        value.insert(
                            "id",
                            match id {
                                Bson::ObjectId(id) => Bson::String(id.to_hex()),
                                other => other,
                            },
                        );
                    }
                    out.push(value);
                }
                Ok(out)
            },
        )?)
        .merge(purge_route(
            db,
            PRIVACY,
            MEDIA,
            PurgeIds::valid,
            move |db, demo, q| {
                let store = store.clone();
                async move {
                    let rows = db
                        .collection::<Document>("assets")
                        .find(doc! {"assetId":{"$in":q.ids}})
                        .projection(doc! {"imageUrl":1})
                        .await?
                        .try_collect()
                        .await?;
                    owner::delete_asset_media(
                        store.as_deref().map(|store| Storage {
                            store,
                            demo,
                            operator: false,
                        }),
                        rows,
                    )
                    .await?;
                    Ok(Receipt { completed: true })
                }
            },
        )?)
        .merge(purge_route(
            db,
            PRIVACY,
            RECORDS,
            PurgeIds::valid,
            |db, _, q| async move {
                db.collection::<Document>("assets")
                    .delete_many(doc! {"assetId":{"$in":q.ids}})
                    .await?;
                Ok(Receipt { completed: true })
            },
        )?))
}
