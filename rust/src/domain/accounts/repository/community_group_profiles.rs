use crate::domain::accounts::mapper::community_group_profile_mapper::workspace_profile;
use axum::http::StatusCode;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
};

pub async fn admit(
    db: &Database,
    group: &Document,
    account: &Document,
) -> mongodb::error::Result<()> {
    if group
        .get_document("policy")
        .and_then(|p| p.get_bool("workspace"))
        != Ok(true)
    {
        return Ok(());
    }
    let id = group.get_str("_id").unwrap_or_default();
    let identity =
        doc! {"workspaceGroupId":id,"accountUserId":account.get_str("userId").unwrap_or_default()};
    db.collection::<Document>("users")
        .update_one(
            identity,
            doc! {"$setOnInsert":workspace_profile(account,id)},
        )
        .upsert(true)
        .await?;
    Ok(())
}

pub async fn apply_policy(
    db: &Database,
    id: &str,
    enabled: bool,
    required: &[String],
) -> mongodb::error::Result<()> {
    use futures_util::TryStreamExt;
    use std::collections::HashSet;
    let users = db.collection::<Document>("users");
    let mut accepted = db
        .collection::<Document>("activityMembers")
        .find(doc! {"ownerType":"community","ownerId":id,"status":"accepted"})
        .projection(doc! {"userId":1})
        .await?;
    let mut missing = HashSet::new();
    while let Some(m) = accepted.try_next().await? {
        if let Ok(uid) = m.get_str("userId") {
            missing.insert(uid.to_owned());
        }
    }
    let mut existing = users
        .find(doc! {"workspaceGroupId":id})
        .projection(doc! {"accountUserId":1})
        .await?;
    while let Some(u) = existing.try_next().await? {
        if let Ok(uid) = u.get_str("accountUserId") {
            missing.remove(uid);
        }
    }
    if !missing.is_empty() {
        let mut rows = users
            .find(doc! {"userId":{"$in":missing.into_iter().collect::<Vec<_>>()}})
            .await?;
        let mut profiles = vec![];
        while let Some(account) = rows.try_next().await? {
            profiles.push(workspace_profile(&account, id));
        }
        if !profiles.is_empty() {
            users.insert_many(profiles).await?;
        }
    }
    if enabled && !required.is_empty() {
        users
            .update_many(
                doc! {"workspaceGroupId":id,"profileDetails.0":{"$exists":true}},
                doc! {"$set":{"profileDetails.$[].rows.$[required].privacy":"Public"}},
            )
            .array_filters(vec![doc! {"required.labelKey":{"$in":required.to_vec()}}])
            .await?;
    }
    Ok(())
}

pub async fn workspace(
    db: &Database,
    uid: &str,
    id: &str,
) -> Result<(Document, Document, Document), StatusCode> {
    const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;
    let group = db
        .collection::<Document>("communityGroups")
        .find_one(doc! {"_id":id})
        .await
        .map_err(|_| STORAGE)?
        .ok_or(StatusCode::NOT_FOUND)?;
    if group.get_str("lifecycleStatus") == Ok("deleted")
        || group
            .get_document("policy")
            .and_then(|d| d.get_bool("workspace"))
            != Ok(true)
    {
        return Err(StatusCode::FORBIDDEN);
    }
    let member = db
        .collection::<Document>("activityMembers")
        .find_one(doc! {"ownerType":"community","ownerId":id,"userId":uid,"status":"accepted"})
        .await
        .map_err(|_| STORAGE)?
        .ok_or(StatusCode::FORBIDDEN)?;
    let selected = db
        .collection::<Document>("users")
        .find_one(doc! {"workspaceGroupId":id,"accountUserId":uid})
        .await
        .map_err(|_| STORAGE)?
        .ok_or(StatusCode::CONFLICT)?;
    Ok((group, member, selected))
}

pub async fn activate(db: &Database, uid: &str, id: Bson) -> Result<(), StatusCode> {
    db.collection::<Document>("users")
        .update_one(
            doc! {"userId":uid,"workspaceGroupId":null},
            doc! {"$set":{"activeWorkspaceGroupId":id}},
        )
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(())
}
