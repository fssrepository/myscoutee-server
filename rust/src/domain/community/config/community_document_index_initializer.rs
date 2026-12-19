use mongodb::{
    Database, IndexModel,
    bson::{Document, doc},
    error::Result,
    options::IndexOptions,
};
pub async fn ensure_indexes(db: &Database) -> Result<()> {
    db.collection::<Document>("communityScheduledTasks")
        .create_indexes([IndexModel::builder()
            .keys(doc! {"baseGroupId":1,"enabled":1,"nextDueAtIso":1,"_id":1})
            .options(
                IndexOptions::builder()
                    .name("community_task_due".to_owned())
                    .build(),
            )
            .build()])
        .await?;
    db.collection::<Document>("serviceOfferings")
        .create_indexes([
            IndexModel::builder()
                .keys(doc! {"baseGroupId":1,"status":1,"ownerAccountId":1,"updatedAtIso":-1})
                .options(
                    IndexOptions::builder()
                        .name("service_base_status_owner".to_owned())
                        .build(),
                )
                .build(),
            IndexModel::builder()
                .keys(doc! {"imageUrls":1})
                .options(
                    IndexOptions::builder()
                        .name("service_images".to_owned())
                        .build(),
                )
                .build(),
        ])
        .await?;
    db.collection::<Document>("communityProviders")
        .create_indexes([IndexModel::builder()
            .keys(doc! {"enabled":1,"sortOrder":1,"name":1,"_id":1})
            .options(
                IndexOptions::builder()
                    .name("community_provider_enabled_sort".to_owned())
                    .build(),
            )
            .build()])
        .await?;
    db.collection::<Document>("serviceCases")
        .create_indexes([
            IndexModel::builder()
                .keys(doc! {"participantAccountIds":1,"status":1,"updatedAtIso":-1,"_id":1})
                .options(
                    IndexOptions::builder()
                        .name("case_participant_updated".to_owned())
                        .build(),
                )
                .build(),
            IndexModel::builder()
                .keys(doc! {"communityId":1,"status":1,"updatedAtIso":-1,"_id":1})
                .options(
                    IndexOptions::builder()
                        .name("case_community_updated".to_owned())
                        .build(),
                )
                .build(),
            IndexModel::builder()
                .keys(doc! {"attentionAccountIds":1,"status":1})
                .options(
                    IndexOptions::builder()
                        .name("case_attention".to_owned())
                        .build(),
                )
                .build(),
        ])
        .await?;
    db.collection::<Document>("communityAnnouncements")
        .create_indexes([
            IndexModel::builder()
                .keys(doc! {"communityId":1,"status":1,"publishedAtIso":-1,"_id":1})
                .options(
                    IndexOptions::builder()
                        .name("announcement_group_status_date".to_owned())
                        .build(),
                )
                .build(),
            IndexModel::builder()
                .keys(doc! {"communityId":1,"status":1,"publishedAtIso":-1,"createdAtIso":-1,"_id":1})
                .options(
                    IndexOptions::builder()
                        .name("announcement_group_status_page".to_owned())
                        .build(),
                )
                .build(),
            IndexModel::builder()
                .keys(doc! {"communityId":1,"status":1,"voting":1,"publishedAtIso":-1,"createdAtIso":-1,"_id":1})
                .options(
                    IndexOptions::builder()
                        .name("announcement_group_status_voting_date".to_owned())
                        .build(),
                )
                .build(),
            IndexModel::builder()
                .keys(doc! {"voteCounters.expiresAtIso":1})
                .options(
                    IndexOptions::builder()
                        .name("announcement_vote_counter_deadline".to_owned())
                        .build(),
                )
                .build(),
            IndexModel::builder()
                .keys(doc! {"status":1,"voting":1,"deadlineIso":1,"closureNotifiedAtIso":1})
                .options(
                    IndexOptions::builder()
                        .name("announcement_closure".to_owned())
                        .build(),
                )
                .build(),
            IndexModel::builder()
                .keys(doc! {"attachments.url":1})
                .options(
                    IndexOptions::builder()
                        .name("announcement_attachment".to_owned())
                        .build(),
                )
                .build(),
            IndexModel::builder()
                .keys(doc! {"documentCleanupPending":1,"_id":1})
                .options(
                    IndexOptions::builder()
                        .name("announcement_document_cleanup".to_owned())
                        .partial_filter_expression(doc! {"documentCleanupPending":true})
                        .build(),
                )
                .build(),
        ])
        .await?;
    Ok(())
}
