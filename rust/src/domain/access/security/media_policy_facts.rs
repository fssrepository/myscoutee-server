use futures_util::future::BoxFuture;
use mongodb::{
    Database,
    bson::{Document, doc},
};
use myscoutee_base::{
    common::bootstrap::Error,
    domain::{
        access::media_policy_facts::visible,
        chat::{mapper::chat::text, service::chat::admin},
    },
};

async fn find(
    db: &Database,
    collection: &str,
    filter: Document,
    fields: &[&str],
) -> Result<Option<Document>, Error> {
    let mut projection = Document::new();
    for field in fields {
        projection.insert(*field, 1);
    }
    Ok(db
        .collection::<Document>(collection)
        .find_one(filter)
        .projection(projection)
        .await?)
}
async fn membership(db: &Database, group: &str, account: &str) -> Result<Option<Document>, Error> {
    find(
        db,
        "activityMembers",
        doc! {"ownerType":"community","ownerId":group,"userId":account,"status":"accepted"},
        &["role"],
    )
    .await
}
pub fn resource_media<'a>(
    db: &'a Database,
    user: &'a Document,
    urls: &'a [String],
) -> BoxFuture<'a, Result<Option<bool>, Error>> {
    Box::pin(async move {
        let viewer = text(user, "userId");
        let account = user.get_str("accountUserId").unwrap_or(viewer);
        if let Some(item) = find(
            db,
            "communityAnnouncements",
            doc! {"attachments.url":{"$in":urls}},
            &["communityId", "status"],
        )
        .await?
        {
            let id = text(&item, "communityId");
            let Some(group) =
                find(db, "communityGroups", doc! {"_id":id}, &["lifecycleStatus"]).await?
            else {
                return Ok(Some(false));
            };
            if matches!(text(&group, "lifecycleStatus"), "deleted" | "under-review") {
                return Ok(Some(false));
            }
            let member = membership(db, id, account).await?;
            return Ok(Some(member.is_some_and(|m| {
                text(&item, "status") == "published" || text(&m, "role") == "Admin"
            })));
        }
        if let Some(item) = find(
            db,
            "campaigns",
            doc! {"$or":[{"imageUrls":{"$in":urls}},{"attachments.url":{"$in":urls}}]},
            &["workspaceGroupId", "status"],
        )
        .await?
        {
            return Ok(Some(
                text(&item, "status") == "published"
                    && item.get_str("workspaceGroupId").ok()
                        == user.get_str("workspaceGroupId").ok(),
            ));
        }
        if let Some(item) = find(
            db,
            "serviceOfferings",
            doc! {"imageUrls":{"$in":urls}},
            &["baseGroupId", "status"],
        )
        .await?
        {
            return Ok(Some(
                text(&item, "status") == "published"
                    && membership(db, text(&item, "baseGroupId"), account)
                        .await?
                        .is_some(),
            ));
        }
        let moderate = |u: &Document| u.get_str("moderationStatus").is_ok() && admin(user);
        let active = |u: &Document| matches!(text(u, "status"), "A" | "active");
        if let Some(item) = find(
            db,
            "assets",
            doc! {"imageUrl":{"$in":urls}},
            &["moderationStatus", "ownerUserId", "visibility", "status"],
        )
        .await?
        {
            return Ok(Some(
                moderate(&item)
                    || active(&item)
                        && visible(
                            db,
                            text(&item, "visibility"),
                            text(&item, "ownerUserId"),
                            viewer,
                        )
                        .await?,
            ));
        }
        if let Some(item) = find(
            db,
            "events",
            doc! {"$or":[{"imageUrl":{"$in":urls}},{"imageUrls":{"$in":urls}}]},
            &[
                "creatorUserId",
                "organizerUserId",
                "admins",
                "acceptedMemberUserIds",
                "invitedMemberUserIds",
                "pendingRequestMemberUserIds",
                "moderationStatus",
                "visibility",
                "status",
            ],
        )
        .await?
        {
            if moderate(&item)
                || viewer == text(&item, "creatorUserId")
                || viewer == text(&item, "organizerUserId")
            {
                return Ok(Some(true));
            }
            for k in [
                "admins",
                "acceptedMemberUserIds",
                "invitedMemberUserIds",
                "pendingRequestMemberUserIds",
            ] {
                if item
                    .get_array(k)
                    .is_ok_and(|values| values.iter().any(|id| id.as_str() == Some(viewer)))
                {
                    return Ok(Some(true));
                }
            }
            return Ok(Some(
                active(&item)
                    && visible(
                        db,
                        text(&item, "visibility"),
                        text(&item, "creatorUserId"),
                        viewer,
                    )
                    .await?,
            ));
        }
        if let Some(item) = find(
            db,
            "photoFeedPosts",
            doc! {"imageUrls":{"$in":urls},"deleted":{"$ne":true}},
            &["moderationStatus"],
        )
        .await?
            && (text(&item, "moderationStatus") == "accepted" || moderate(&item))
        {
            return Ok(Some(true));
        }
        Ok(None)
    })
}
