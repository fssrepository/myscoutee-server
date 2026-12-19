use super::{PRIVACY, owner};
use axum::Router;
use futures_util::TryStreamExt;
use mongodb::bson::{Document, doc};
use myscoutee_base::{
    common::{
        bootstrap::{Databases, Error},
        mongo_id,
        transport::{JobScope, PurgeIds, Receipt, UserCommand, purge_route, valid_ids},
    },
    domain::media::{S3Store, Storage},
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
pub const FIND: &str = "/_internal/v1/events/event-privacy/find-owned-events-for-purge";
pub const DELETE: &str = "/_internal/v1/events/event-privacy/purge-owned-events";
pub const MEMBERS: &str = "/_internal/v1/events/event-privacy/purge-asset-memberships";
pub const RESOURCES: &str = "/_internal/v1/events/event-privacy/purge-activity-resources";
#[derive(Deserialize, Serialize)]
pub struct Target {
    #[serde(alias = "_id", deserialize_with = "mongo_id::deserialize")]
    pub id: String,
    #[serde(rename = "sourceId")]
    pub source_id: Option<String>,
}
#[derive(Deserialize, Serialize)]
pub struct Targets {
    pub targets: Vec<Target>,
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Owned {
    pub scope: JobScope,
    pub document_ids: Vec<String>,
    pub sources: Vec<String>,
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Resources {
    #[serde(flatten)]
    pub user: UserCommand,
    pub event_ids: Vec<String>,
    pub asset_ids: Vec<String>,
}
pub fn routes(db: &Databases) -> Result<Router, Error> {
    let store = S3Store::from_env()?.map(Arc::new);
    Ok(Router::new()
        .merge(purge_route(
            db,
            PRIVACY,
            FIND,
            UserCommand::valid,
            |db, _, q| async move {
                let targets = db
                    .collection::<Target>("events")
                    .find(doc! {"$or":[{"ownerUserId":&q.user_id},{"creatorUserId":&q.user_id}]})
                    .projection(doc! {"sourceId":1})
                    .limit(4097)
                    .await?
                    .try_collect::<Vec<_>>()
                    .await?;
                if targets.len() > 4096 {
                    return Err("too many event targets".into());
                }
                Ok(Targets { targets })
            },
        )?)
        .merge(purge_route(
            db,
            PRIVACY,
            DELETE,
            |q: &Owned| q.scope.valid() && valid_ids(&q.document_ids) && valid_ids(&q.sources),
            move |db, demo, q| {
                let store = store.clone();
                async move {
                    let ids = q
                        .document_ids
                        .iter()
                        .map(|id| mongo_id::value(id))
                        .collect::<Vec<_>>();
                    let events = if ids.is_empty() {
                        vec![]
                    } else {
                        db.collection::<Document>("events")
                            .find(doc! {"_id":{"$in":&ids}})
                            .projection(doc! {"imageUrl":1})
                            .await?
                            .try_collect()
                            .await?
                    };
                    owner::delete_owned_events(
                        &db,
                        store.as_deref().map(|store| Storage {
                            store,
                            demo,
                            operator: false,
                        }),
                        events,
                        ids,
                        &q.sources,
                    )
                    .await?;
                    Ok(Receipt { completed: true })
                }
            },
        )?)
        .merge(purge_route(
            db,
            PRIVACY,
            MEMBERS,
            PurgeIds::valid,
            |db, _, q| async move {
                owner::purge_memberships(&db, "asset", &q.ids).await?;
                Ok(Receipt { completed: true })
            },
        )?)
        .merge(purge_route(
            db,
            PRIVACY,
            RESOURCES,
            |q: &Resources| q.user.valid() && valid_ids(&q.event_ids) && valid_ids(&q.asset_ids),
            |db, _, q| async move {
                owner::purge_activity_resources(&db, &q.user.user_id, &q.event_ids, &q.asset_ids)
                    .await?;
                Ok(Receipt { completed: true })
            },
        )?))
}
