use super::{
    asset_requests::{
        delete_assignment_scope_requests, delete_event_assignment_requests,
        sync_requests_from_members,
    },
    asset_tickets::text,
};
use crate::domain::{
    access::security::member_policy_facts::event_member_allowed,
    events::service::{
        activities_resources as events, event_member_actions::deleted_member_fields,
    },
};
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
    error::{Error, Result},
    options::UpdateOneModel,
};
use myscoutee_base::{common::distinct_ids, domain::notifications::NotificationDelivery};
use std::collections::{HashMap, HashSet};

async fn clear_asset_members(
    db: &Database,
    ids: &[String],
    users: Option<&[String]>,
    actor: &str,
    now: &str,
    synced: &mut HashMap<String, String>,
) -> Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let mut assets = db
        .collection::<Document>("assets")
        .find(doc! {"assetId":{"$in":ids}})
        .await?;
    let mut by_id = HashMap::new();
    while let Some(asset) = assets.try_next().await? {
        by_id.insert(text(&asset, "assetId").to_string(), asset);
    }
    let collection = db.collection::<Document>("activityMembers");
    let mut members = collection
        .find(doc! {"ownerType":"asset","ownerId":{"$in":ids}})
        .await?;
    let mut grouped: HashMap<String, Vec<Document>> = HashMap::new();
    let mut changed = HashSet::new();
    let fields = deleted_member_fields(actor, now);
    let mut writes = Vec::new();
    while let Some(mut member) = members.try_next().await? {
        let id = text(&member, "ownerId").to_string();
        let uid = text(&member, "userId");
        let Some(asset) = by_id.get(&id) else {
            continue;
        };
        let owner = text(asset, "ownerUserId");
        let remove = users.map_or(!owner.is_empty(), |list| list.iter().any(|u| u == uid));
        if !uid.is_empty() && uid != owner && text(&member, "status") != "deleted" && remove {
            let filter = doc! {"_id":member.get("_id"),"ownerType":"asset","ownerId":&id,"userId":uid,"status":member.get("status")};
            writes.push(
                UpdateOneModel::builder()
                    .namespace(collection.namespace())
                    .filter(filter)
                    .update(doc! {"$set":&fields})
                    .build(),
            );
            member.extend(fields.clone());
            changed.insert(id.clone());
        }
        grouped.entry(id).or_default().push(member);
    }
    if writes.is_empty() {
        return Ok(());
    }
    let n = writes.len() as i64;
    if db.client().bulk_write(writes).await?.matched_count != n {
        return Err(Error::custom("asset membership changed concurrently"));
    }
    for id in ids {
        if users.is_none() && !changed.contains(id) {
            continue;
        }
        let Some(members) = grouped.get(id) else {
            continue;
        };
        sync_requests_from_members(db, &by_id[id], members).await?;
        synced.insert(id.clone(), text(&by_id[id], "ownerUserId").into());
    }
    Ok(())
}

pub async fn remove_event_members(
    db: &Database,
    event: &str,
    users: &[String],
    user: &Document,
    now: &str,
    outbox: &impl NotificationDelivery,
) -> Result<HashMap<String, String>> {
    let users = distinct_ids(users.iter().map(String::as_str));
    let mut synced = HashMap::new();
    if users.is_empty() || event.is_empty() {
        return Ok(synced);
    }
    let records = events::event_resource_records(db, event).await?;
    if records.is_empty() {
        return Ok(synced);
    }
    let actor = text(user, "userId");
    let referenced: Vec<_> = records
        .iter()
        .flat_map(events::referenced_asset_ids)
        .collect();
    let ids = distinct_ids(referenced.iter().map(String::as_str));
    let changed = delete_event_assignment_requests(db, &ids, &users, event, actor, now).await?;
    let mut seen = HashSet::new();
    for r in &records {
        let scope = (text(r, "ownerId"), text(r, "subEventId"));
        if events::referenced_asset_ids(r)
            .iter()
            .any(|id| changed.contains(id))
            && seen.insert(scope)
        {
            events::refresh_resource_metrics_for_scope(db, scope.0, scope.1, actor).await?;
        }
    }
    clear_asset_members(db, &ids, Some(&users), actor, now, &mut synced).await?;
    if !event_member_allowed(db, "resource.assign.cleanup", event, user).await? {
        return Ok(synced);
    }
    let mut removed = Vec::new();
    let mut scopes = Vec::new();
    for mut row in events::event_resource_records(db, event).await? {
        let Some(ended) =
            events::cleanup_managed_resources(db, &mut row, &users, actor, now, outbox).await?
        else {
            continue;
        };
        let owner = text(&row, "ownerId");
        let sub = text(&row, "subEventId");
        delete_assignment_scope_requests(
            db,
            text(&row, "assetOwnerUserId"),
            &ended,
            owner,
            sub,
            actor,
            now,
        )
        .await?;
        removed.extend(ended);
        let scope = (owner.to_string(), sub.to_string());
        if !scopes.contains(&scope) {
            scopes.push(scope)
        }
    }
    events::refresh_resource_projections(db, &scopes).await?;
    clear_asset_members(
        db,
        &distinct_ids(removed.iter().map(String::as_str)),
        None,
        actor,
        now,
        &mut synced,
    )
    .await?;
    Ok(synced)
}
