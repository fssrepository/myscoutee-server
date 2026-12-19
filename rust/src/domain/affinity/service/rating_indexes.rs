use super::{campaign_rating_projection, home_game_rating_projection, pair_rating_projection};
use mongodb::{
    Database, IndexModel,
    bson::{Document, doc},
    error::Result,
    options::IndexOptions,
};
pub async fn initialize(db: &Database) -> Result<()> {
    db.collection::<Document>("userRates").create_indexes([
("user_rate_sync_key",doc!{"syncKey":1},true,true),
("user_rate_owner_mode_updated_v2",doc!{"ownerUserId":1,"mode":1,"updatedDate":-1},false,false),
("user_rate_primary_lookup_v2",doc!{"relatedUserId":1,"updatedDate":-1},false,false),
("user_rate_secondary_lookup_v2",doc!{"secondaryRelatedUserId":1,"updatedDate":-1},false,true),
("user_rate_owner_primary_mode_v2",doc!{"ownerUserId":1,"relatedUserId":1,"secondaryRelatedUserId":1,"mode":1},false,false),
("user_rate_owner_mode_target_campaign_unique_v2",doc!{"ownerUserId":1,"mode":1,"relatedUserId":1,"secondaryRelatedUserId":1,"campaignId":1},true,false),
("user_rate_pair_lookup_v2",doc!{"relatedUserId":1,"secondaryRelatedUserId":1,"mode":1},false,false),
].map(|(name,keys,unique,sparse)|IndexModel::builder().keys(keys).options(IndexOptions::builder().name(name.to_owned()).unique(unique).sparse(sparse).build()).build())).await?;
    db.collection::<Document>("userAffinityEdges")
        .create_indexes(
            [
                (
                    "user_affinity_edge_pair_key",
                    doc! {"pairKey":1},
                    true,
                    false,
                ),
                (
                    "user_affinity_edge_left_right",
                    doc! {"leftUserId":1,"rightUserId":1},
                    true,
                    false,
                ),
                (
                    "user_affinity_edge_left_weight",
                    doc! {"leftUserId":1,"edgeWeight":-1},
                    false,
                    false,
                ),
                (
                    "user_affinity_edge_right_weight",
                    doc! {"rightUserId":1,"edgeWeight":-1},
                    false,
                    false,
                ),
            ]
            .map(|(name, keys, unique, sparse)| {
                IndexModel::builder()
                    .keys(keys)
                    .options(
                        IndexOptions::builder()
                            .name(name.to_owned())
                            .unique(unique)
                            .sparse(sparse)
                            .build(),
                    )
                    .build()
            }),
        )
        .await?;
    db.collection::<Document>("campaignRatingSummaries")
        .create_indexes(
            [
                ("leftUserId_1", doc! {"leftUserId":1}, false, false),
                ("rightUserId_1", doc! {"rightUserId":1}, false, false),
            ]
            .map(|(name, keys, unique, sparse)| {
                IndexModel::builder()
                    .keys(keys)
                    .options(
                        IndexOptions::builder()
                            .name(name.to_owned())
                            .unique(unique)
                            .sparse(sparse)
                            .build(),
                    )
                    .build()
            }),
        )
        .await?;
    pair_rating_projection::rebuild(db, None).await?;
    campaign_rating_projection::backfill(db).await?;
    home_game_rating_projection::backfill(db).await
}
