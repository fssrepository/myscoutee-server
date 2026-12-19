use super::super::repository::photo_feed::POSTS;
use mongodb::{
    Database, IndexModel,
    bson::{Document, doc},
    options::IndexOptions,
};
pub async fn ensure_indexes(db: &Database) -> mongodb::error::Result<()> {
    for (name, defs) in [
        (
            "helpCenterAudit",
            vec![
                ("help_audit_created", doc! {"createdDate":-1}),
                (
                    "help_audit_revision_created",
                    doc! {"revisionId":1,"createdDate":-1},
                ),
                (
                    "help_audit_document_created",
                    doc! {"documentType":1,"createdDate":-1},
                ),
            ],
        ),
        (
            "ideaPosts",
            vec![
                ("idea_post_content_lang", doc! {"contentKey":1,"lang":1}),
                (
                    "idea_post_lang_submitted",
                    doc! {"lang":1,"submittedAtIso":-1},
                ),
                (
                    "idea_post_lang_published_submitted",
                    doc! {"lang":1,"published":1,"submittedAtIso":-1},
                ),
                (
                    "idea_post_public_page",
                    doc! {"lang":1,"published":1,"submittedAtIso":-1,"_id":-1},
                ),
                (
                    "idea_post_public_featured_preview",
                    doc! {"lang":1,"published":1,"featured":1,"submittedAtIso":-1,"_id":-1},
                ),
                (
                    "idea_post_published_submitted",
                    doc! {"published":1,"submittedAtIso":-1},
                ),
                (
                    "idea_post_featured_submitted",
                    doc! {"featured":1,"published":1,"submittedAtIso":-1},
                ),
                (
                    "idea_post_trashed_submitted",
                    doc! {"trashed":1,"submittedAtIso":-1},
                ),
            ],
        ),
        (
            "countryPartitions",
            vec![
                ("country_partition_key", doc! {"partitionKey":1}),
                ("country_partition_code", doc! {"countryCode":1}),
                ("country_partition_geometry", doc! {"geometry":"2dsphere"}),
            ],
        ),
        (
            POSTS,
            vec![
                ("feed_location", doc! {"locationGeo":"2dsphere"}),
                ("feed_media", doc! {"imageUrls":1}),
                (
                    "feed_owner_buckets",
                    doc! {"creatorUserId":1,"deleted":1,"moderationStatus":1},
                ),
            ],
        ),
        (
            "photoFeedViews",
            vec![("feed_viewer_post", doc! {"postId":1,"userId":1})],
        ),
        (
            "contentModerationItems",
            vec![
                ("moderation_page", doc! {"category":1,"status":1,"_id":1}),
                ("moderation_all_page", doc! {"status":1,"_id":1}),
                ("moderation_due", doc! {"status":1,"submittedAtIso":1}),
            ],
        ),
    ] {
        let indexes = defs.into_iter().map(|(index, keys)| {
            IndexModel::builder()
                .keys(keys)
                .options(
                    IndexOptions::builder()
                        .name(index.to_string())
                        .unique(
                            matches!(
                                index,
                                "feed_viewer_post"
                                    | "idea_post_content_lang"
                                    | "country_partition_key"
                                    | "country_partition_code"
                            )
                            .then_some(true),
                        )
                        .sparse((index == "country_partition_code").then_some(true))
                        .build(),
                )
                .build()
        });
        db.collection::<Document>(name)
            .create_indexes(indexes)
            .await?;
    }
    Ok(())
}
