use super::{absolute_affinity::text, pair_rating_projection::rebuild};
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
    error::Result,
};
use myscoutee_base::common::delete_by_any_field;
use std::collections::HashSet;
pub async fn purge_ratings(db: &Database, user: &str) -> Result<()> {
    let fields = [
        "ownerUserId",
        "relatedUserId",
        "secondaryRelatedUserId",
        "bridgeUserId",
        "createdUser",
        "updatedUser",
    ];
    let clauses = fields.map(|name| doc! {name:user}).to_vec();
    let mut pairs = db
        .collection::<Document>("userRates")
        .find(doc! {"mode":"pair","$or":clauses})
        .projection(doc! {"relatedUserId":1,"secondaryRelatedUserId":1})
        .await?;
    let mut affected = HashSet::new();
    while let Some(pair) = pairs.try_next().await? {
        let (a, b) = (
            text(&pair, "relatedUserId"),
            text(&pair, "secondaryRelatedUserId"),
        );
        if a != user && b != user && !a.is_empty() && !b.is_empty() {
            affected.insert(a.to_owned());
            affected.insert(b.to_owned());
        }
    }
    delete_by_any_field(db, "userRates", user, &fields).await?;
    rebuild(db, Some(affected.into_iter().collect())).await
}

pub async fn purge_edges(db: &mongodb::Database, user: &str) -> mongodb::error::Result<()> {
    myscoutee_base::common::delete_by_any_field(
        db,
        "userAffinityEdges",
        user,
        &["leftUserId", "rightUserId"],
    )
    .await
}

pub async fn purge_tasks(db: &mongodb::Database, user: &str) -> mongodb::error::Result<()> {
    myscoutee_base::common::delete_by_any_field(
        db,
        "affinityRecomputeTasks",
        user,
        &["targetId", "createdUser", "updatedUser"],
    )
    .await?;
    myscoutee_base::common::delete_by_any_field(
        db,
        "affinityRecomputeTasks",
        &format!("USER:{user}"),
        &["targetId"],
    )
    .await
}

pub async fn anonymize_authors(db: &mongodb::Database, user: &str) -> mongodb::error::Result<()> {
    myscoutee_base::common::anonymize(db, "affinityConfigs", user, &["changedUser"]).await
}
