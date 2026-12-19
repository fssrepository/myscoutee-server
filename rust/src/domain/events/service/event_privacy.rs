use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
};
use myscoutee_base::{
    common::{bootstrap::Error, delete_by_any_field},
    domain::accounts::service::deleted_account_purge::PurgeContext,
};

pub async fn purge_owned_events(pc: &mut PurgeContext) -> Result<(), Error> {
    let user = &pc.job.user_id;
    let events = pc.db.collection::<Document>("events");
    let owned = events
        .find(doc! {"$or":[{"ownerUserId":user},{"creatorUserId":user}]})
        .projection(doc! {"sourceId":1,"imageUrl":1})
        .await?
        .try_collect::<Vec<_>>()
        .await?;
    let ids = owned
        .iter()
        .filter_map(|row| row.get("_id").cloned())
        .collect::<Vec<_>>();
    let sources = owned
        .iter()
        .filter_map(|row| row.get_str("sourceId").ok().map(str::to_owned))
        .collect::<Vec<_>>();
    pc.remember_owned(&sources, &[]).await?;
    delete_owned_events(&pc.db, pc.storage(), owned, ids, &pc.job.owned_event_ids).await
}
pub async fn delete_owned_events(
    db: &Database,
    storage: Option<
        myscoutee_base::domain::media::Storage<'_, myscoutee_base::domain::media::S3Store>,
    >,
    owned: Vec<Document>,
    ids: Vec<Bson>,
    sources: &[String],
) -> Result<(), Error> {
    let events = db.collection::<Document>("events");
    if let Some(storage) = storage {
        for event in owned {
            storage
                .delete(event.get_str("imageUrl").unwrap_or_default())
                .await?
        }
    }
    purge_memberships(db, "event", sources).await?;
    if !ids.is_empty() {
        events.delete_many(doc! {"_id":{"$in":ids}}).await?;
    }
    Ok(())
}

pub async fn purge_memberships(db: &Database, owner: &str, ids: &[String]) -> Result<(), Error> {
    if !ids.is_empty() {
        db.collection::<Document>("activityMembers")
            .delete_many(doc! {"ownerType":owner,"ownerId":{"$in":ids.to_vec()}})
            .await?;
    }
    Ok(())
}
pub async fn purge_member(db: &Database, user: &str) -> Result<(), Error> {
    db.collection::<Document>("activityMembers")
        .delete_many(doc! {"ownerType":{"$in":["event","asset"]},"userId":user})
        .await?;
    Ok(())
}
pub async fn purge_managed_admins(db: &Database, user: &str) -> Result<(), Error> {
    db.collection::<Document>("events")
        .update_many(doc! {"admins":user}, doc! {"$pull":{"admins":user}})
        .await?;
    Ok(())
}
const FIELDS: [&str; 3] = [
    "supplyContributionEntriesByAssetId",
    "assetSettingsByType",
    "assetAssignmentIds",
];
fn clean_resources(row: &Document, user: &str, assets: &[String]) -> Document {
    let mut changes = Document::new();
    for name in FIELDS {
        let Ok(current) = row.get_document(name) else {
            continue;
        };
        let mut next = Document::new();
        let mut changed = false;
        for (group, entries) in current {
            if name == "assetSettingsByType" {
                let Some(entries) = entries.as_document() else {
                    continue;
                };
                let kept = entries
                    .iter()
                    .filter(|(_, item)| {
                        item.as_document()
                            .and_then(|d| d.get_str("addedByUserId").ok())
                            .map(str::trim)
                            != Some(user)
                    })
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect::<Document>();
                changed |= kept.len() != entries.len();
                if !kept.is_empty() {
                    next.insert(group, kept);
                }
            } else {
                let Some(entries) = entries.as_array() else {
                    continue;
                };
                let kept = entries
                    .iter()
                    .filter(|item| {
                        if name == "assetAssignmentIds" {
                            !assets
                                .iter()
                                .any(|id| id == item.as_str().unwrap_or_default().trim())
                        } else {
                            item.as_document().is_some_and(|d| {
                                d.get_str("userId").unwrap_or_default().trim() != user
                            })
                        }
                    })
                    .cloned()
                    .collect::<Vec<Bson>>();
                changed |= kept.len() != entries.len();
                if !kept.is_empty() {
                    next.insert(group, kept);
                }
            }
        }
        if changed {
            changes.insert(name, next);
        }
    }
    changes
}
pub async fn purge_activity_resources(
    db: &Database,
    user: &str,
    event_ids: &[String],
    asset_ids: &[String],
) -> Result<(), Error> {
    let c = db.collection::<Document>("activityResources");
    delete_by_any_field(
        db,
        "activityResources",
        user,
        &["assetOwnerUserId", "createdUser", "updatedUser"],
    )
    .await?;
    if !event_ids.is_empty() {
        c.delete_many(doc! {"ownerId":{"$in":event_ids.to_vec()}})
            .await?;
    }
    let query = FIELDS.map(|name| doc! {name:{"$exists":true}}).to_vec();
    let projection = FIELDS
        .into_iter()
        .map(|name| (name.to_owned(), Bson::Int32(1)))
        .collect::<Document>();
    let mut cursor = c.find(doc! {"$or":query}).projection(projection).await?;
    while let Some(row) = cursor.try_next().await? {
        let changes = clean_resources(&row, user, asset_ids);
        if changes.is_empty() {
            continue;
        }
        let mut filter = doc! {"_id":row.get("_id").ok_or("missing activity resource id")?};
        for key in changes.keys() {
            filter.insert(
                key,
                row.get(key)
                    .ok_or("missing activity resource field")?
                    .clone(),
            );
        }
        if c.update_one(filter, doc! {"$set":changes})
            .await?
            .matched_count
            == 0
        {
            return Err("activity resource changed during account purge".into());
        }
    }
    Ok(())
}

pub async fn anonymize_ticket_audit(
    db: &mongodb::Database,
    user: &str,
) -> mongodb::error::Result<()> {
    myscoutee_base::common::anonymize(
        db,
        "eventTicketAudit",
        user,
        &["holderUserId", "actorUserId", "originalUsedByUserId"],
    )
    .await
}

pub async fn purge_leaderboard(db: &mongodb::Database, user: &str) -> mongodb::error::Result<()> {
    myscoutee_base::common::delete_by_any_field(
        db,
        "eventLeaderboardEntries",
        user,
        &[
            "memberId",
            "homeMemberId",
            "awayMemberId",
            "createdUser",
            "updatedUser",
        ],
    )
    .await
}

pub async fn anonymize_scheduler_markers(
    db: &mongodb::Database,
    user: &str,
) -> mongodb::error::Result<()> {
    myscoutee_base::common::anonymize(db, "schedulerPlanMarkers", user, &["updatedUser"]).await
}
