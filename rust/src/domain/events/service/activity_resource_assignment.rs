use super::{
    activities_members::{member_id, refresh_event_members, text},
    activities_resources::{
        assignment_removals, authorization_event_id, filter_resource_assets, notify_removed_assets,
        referenced_asset_ids, require_resource_group_member, resource_access, resource_details,
        resource_event, resource_manager, resource_metrics, resource_participants, resource_scope,
        take_child, update_resource_counters, write_resource_snapshot,
    },
    member_directory::profiles,
};
use crate::domain::{
    access::security::member_policy_facts::event_member_allowed,
    assets::service::{
        asset_requests::delete_assignment_scope_requests, assets::assignable_asset_details,
    },
    events::{
        dto::activity_resource_dtos::ActivitySubEventResourceState,
        mapper::activity_sub_event_resource::{entries, resource_contribution, resource_state},
    },
};
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
};
use myscoutee_base::{
    common::{distinct_ids, first_non_blank, iso},
    domain::{
        accounts::profile_strings,
        notifications::{NotificationDelivery, NotificationIntent},
    },
};
use std::collections::{HashMap, HashSet};
use time::OffsetDateTime;
use uuid::Uuid;

async fn assignment_subject(
    db: &Database,
    user: &Document,
    owner: &str,
    sub: &str,
    target: &str,
) -> Result<Document, StatusCode> {
    let actor = text(user, "userId");
    let event = authorization_event_id(owner, sub);
    if actor.is_empty() || event.is_empty() {
        return Err(StatusCode::FORBIDDEN);
    }
    let storage = |_| StatusCode::SERVICE_UNAVAILABLE;
    let own = actor == target
        && event_member_allowed(db, "resource.assign.submit", event, user)
            .await
            .map_err(storage)?;
    if !own
        && !event_member_allowed(db, "resource.assign.manage", event, user)
            .await
            .map_err(storage)?
    {
        return Err(StatusCode::FORBIDDEN);
    }
    let subject = if actor == target {
        user.clone()
    } else {
        profiles(
            db,
            vec![target.to_owned()],
            doc! {"accountUserId":1,"workspaceGroupId":1,"profileStatus":1,"status":1},
        )
        .await
        .map_err(storage)?
        .remove(target)
        .ok_or(StatusCode::FORBIDDEN)?
    };
    resource_access(db, &subject, owner, sub).await?;
    if let Some((root, group)) = owner.split_once(&format!(":{sub}:"))
        && !root.is_empty()
        && !group.is_empty()
    {
        require_resource_group_member(db, owner, sub, actor).await?;
        if actor != target {
            require_resource_group_member(db, owner, sub, target).await?
        }
    }
    Ok(subject)
}

fn assignment_record(q: ActivitySubEventResourceState, now: &str) -> Document {
    let mut assignments = Document::new();
    let mut settings = Document::new();
    let mut supplies = Document::new();
    for (k, v) in q.asset_assignment_ids {
        let ids = distinct_ids(v.iter().map(String::as_str));
        if !ids.is_empty() {
            assignments.insert(k.trim(), ids);
        }
    }
    for (k, group) in q.asset_settings_by_type {
        let mut values = Document::new();
        for (key, v) in group {
            let id = key.trim();
            if id.is_empty() {
                continue;
            }
            let routes = distinct_ids(v.routes.iter().map(String::as_str));
            let enabled = v.route_enabled.unwrap_or(!routes.is_empty());
            let count = |v: Option<i64>| v.unwrap_or_default().clamp(0, i32::MAX as i64) as i32;
            values.insert(id,doc!{"capacityMin":count(v.capacity_min),"capacityMax":count(v.capacity_max),"quantity":count(v.quantity),"addedByUserId":first_non_blank([v.added_by_user_id.as_deref().unwrap_or_default()]),"routeEnabled":enabled,"routes":routes});
        }
        if !values.is_empty() {
            settings.insert(k.trim(), values);
        }
    }
    for (key, items) in q.supply_contribution_entries_by_asset_id {
        let id = key.trim();
        if id.is_empty() || items.is_empty() {
            continue;
        }
        let entries:Vec<_>=items.into_iter().map(|item|{
 let entry=first_non_blank([item.id.as_str()]).map(str::to_owned).unwrap_or_else(||Uuid::new_v4().to_string());
 doc!{"_id":entry,"userId":first_non_blank([item.user_id.as_str()]),"quantity":item.quantity.clamp(0,i32::MAX as i64)as i32,"addedAtIso":first_non_blank([item.added_at_iso.as_str(),now])}
 }).collect();
        supplies.insert(id, entries);
    }
    doc! {"ownerId":q.owner_id.trim(),"subEventId":q.sub_event_id.trim(),"assetOwnerUserId":q.asset_owner_user_id.trim(),"assetAssignmentIds":assignments,"assetSettingsByType":settings,"supplyContributionEntriesByAssetId":supplies}
}

pub async fn replace(
    db: &Database,
    user: &Document,
    q: ActivitySubEventResourceState,
    outbox: &impl NotificationDelivery,
) -> Result<Option<ActivitySubEventResourceState>, StatusCode> {
    let owner = q.owner_id.trim().to_owned();
    let sub = q.sub_event_id.trim().to_owned();
    let target = q.asset_owner_user_id.trim().to_owned();
    let (owner, sub, target) = (owner.as_str(), sub.as_str(), target.as_str());
    if [owner, sub, target].contains(&"") {
        return Ok(None);
    }
    let actor = text(user, "userId");
    let subject = assignment_subject(db, user, owner, sub, target).await?;
    let now = iso(OffsetDateTime::now_utc());
    let mut record = assignment_record(q, &now);
    let storage = |_| StatusCode::SERVICE_UNAVAILABLE;
    let cards = assignable_asset_details(db, &subject, owner, sub, referenced_asset_ids(&record))
        .await
        .map_err(storage)?;
    let titles: HashMap<_, _> = cards
        .iter()
        .map(|c| (c.id.clone(), c.title.clone()))
        .collect();
    let supplies = take_child(&mut record, "supplyContributionEntriesByAssetId");
    filter_resource_assets(&mut record, |id| titles.contains_key(id));
    let mut eligible: HashSet<_> = titles.keys().cloned().collect();
    let mut previous = Document::new();
    let mut rows = db
        .collection::<Document>("activityResources")
        .find(resource_scope(owner, sub))
        .await
        .map_err(storage)?;
    while let Some(row) = rows.try_next().await.map_err(storage)? {
        if let Ok(assigned) = row.get_document("assetAssignmentIds") {
            eligible.extend(profile_strings(assigned, "Supplies"));
        }
        if text(&row, "assetOwnerUserId") == target {
            previous = row
        }
    }
    let supplies: Document = supplies
        .into_iter()
        .filter(|(id, _)| eligible.contains(id))
        .collect();
    record.insert("supplyContributionEntriesByAssetId", supplies);
    let (removed, valid) = match previous.get_document("assetAssignmentIds") {
        Ok(before) => assignment_removals(&record, before, Some(&previous)),
        Err(_) => (Vec::new(), true),
    };
    if !valid {
        return Err(StatusCode::CONFLICT);
    }
    let changes = supply_changes(&previous, &record)?;
    let mut ended = Vec::with_capacity(removed.len());
    for (id, kind) in &removed {
        if actor != resource_manager(&previous, kind, id) {
            return Err(StatusCode::FORBIDDEN);
        }
        ended.push(id.clone());
    }
    let existing = !previous.is_empty();
    if existing {
        record.insert("_id", previous.get("_id"));
        record.insert("updatedDate", previous.get("updatedDate"));
    }
    record.insert(
        "syncKey",
        first_non_blank([text(&previous, "syncKey")])
            .map(str::to_owned)
            .unwrap_or_else(|| Uuid::new_v4().to_string()),
    );
    record.insert(
        "recordId",
        first_non_blank([text(&previous, "recordId")])
            .map(str::to_owned)
            .unwrap_or_else(|| format!("{target}:{owner}:{sub}:{}", Uuid::new_v4())),
    );
    record.insert("ownerKey", format!("{target}:{owner}"));
    record.insert("status", "A");
    record.insert(
        "createdDate",
        first_non_blank([text(&previous, "createdDate"), &now]),
    );
    record.insert(
        "createdUser",
        if existing {
            text(&previous, "createdUser")
        } else {
            target
        },
    );
    let (refs, excluded) = resource_details(db, titles.keys().cloned().collect())
        .await
        .map_err(storage)?;
    let metrics = resource_metrics(&record, &refs, &excluded);
    let group = write_resource_snapshot(db, &mut record, metrics, actor, &now, existing, true)
        .await
        .map_err(storage)?;
    let totals = update_resource_counters(db, owner, sub)
        .await
        .map_err(storage)?;
    notify_supplies(db, outbox, changes, &record, actor, &titles)
        .await
        .map_err(storage)?;
    notify_removed_assets(db, outbox, &record, removed, actor, &now)
        .await
        .map_err(storage)?;
    if !ended.is_empty() {
        delete_assignment_scope_requests(
            db,
            target,
            &distinct_ids(ended.iter().map(String::as_str)),
            owner,
            sub,
            actor,
            &now,
        )
        .await
        .map_err(storage)?;
    }
    refresh_event_members(db, owner, true)
        .await
        .map_err(storage)?;
    record.insert(
        "resourceMetricsByType",
        if totals.is_empty() { group } else { totals },
    );
    Ok(Some(resource_state(&record, cards)))
}

#[derive(Default)]
struct SupplyNotice {
    asset: String,
    entry: String,
    contributor: String,
    action: &'static str,
    quantity: i64,
}

fn supply_changes(before: &Document, after: &Document) -> Result<Vec<SupplyNotice>, StatusCode> {
    let mut changes = Vec::new();
    let assigned = |row: &Document| {
        row.get_document("assetAssignmentIds")
            .map(|d| profile_strings(d, "Supplies"))
            .unwrap_or_default()
    };
    let old = assigned(before);
    for asset in assigned(after) {
        if !old.contains(&asset) {
            changes.push(SupplyNotice {
                asset,
                ..Default::default()
            })
        }
    }
    let key = "supplyContributionEntriesByAssetId";
    for (from, to, action) in [(before, after, "added"), (after, before, "removed")] {
        for (asset, raw) in entries(to, key) {
            let previous: HashMap<_, _> = from
                .get_document(key)
                .and_then(|m| m.get_array(asset))
                .into_iter()
                .flatten()
                .filter_map(Bson::as_document)
                .map(|d| {
                    let id = first_non_blank([text(d, "id")])
                        .map(str::to_owned)
                        .unwrap_or_else(|| member_id(d));
                    (id, text(d, "userId"))
                })
                .collect();
            for row in raw
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Bson::as_document)
            {
                let item = resource_contribution(row);
                if let Some(&contributor) = previous.get(&item.id) {
                    if contributor != item.user_id {
                        return Err(StatusCode::CONFLICT);
                    }
                } else if !item.id.is_empty() && item.quantity > 0 {
                    changes.push(SupplyNotice {
                        asset: asset.to_owned(),
                        entry: item.id,
                        contributor: item.user_id,
                        action,
                        quantity: item.quantity,
                    })
                }
            }
        }
    }
    Ok(changes)
}

async fn notify_supplies(
    db: &Database,
    outbox: &impl NotificationDelivery,
    changes: Vec<SupplyNotice>,
    after: &Document,
    actor: &str,
    titles: &HashMap<String, String>,
) -> mongodb::error::Result<()> {
    if changes.is_empty() {
        return Ok(());
    }
    let owner = text(after, "ownerId");
    let sub = text(after, "subEventId");
    let users = resource_participants(db, owner, sub).await?;
    let users = distinct_ids(users.iter().map(String::as_str).filter(|uid| *uid != actor));
    if users.is_empty() {
        return Ok(());
    }
    let event_id = authorization_event_id(owner, sub);
    let event = resource_event(db, event_id).await?;
    let logo = "/assets/logo/heart.webp";
    let event_title = first_non_blank([text(&event, "title")]).unwrap_or("Event");
    for v in changes {
        let id = &v.asset;
        let title = titles
            .get(id)
            .map(String::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("Supplies");
        let mut payload: std::collections::BTreeMap<String, String> = [
            ("eventId", event_id),
            ("eventTitle", event_title),
            ("ownerId", owner),
            ("subEventId", sub),
            ("assetId", id.as_str()),
            ("assetTitle", title),
            ("resourceType", "Supplies"),
            ("notification_tone", "info"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
        let mut suffix = format!("{owner}-{sub}-{id}");
        let (kind, headline, body) = if v.action.is_empty() {
            (
                "event-supplies-open".to_string(),
                "Supplies requested".to_string(),
                format!("Contributions open · {title}"),
            )
        } else {
            let action = v.action;
            suffix.push_str(&format!("-{}", v.entry));
            payload.insert("contributionEntryId".into(), v.entry);
            payload.insert(
                "contributorUserId".into(),
                first_non_blank([v.contributor.as_str(), actor])
                    .unwrap_or_default()
                    .into(),
            );
            payload.insert("quantity".into(), v.quantity.to_string());
            (
                format!("event-supplies-contribution-{action}"),
                format!("Supplies contribution {action}"),
                format!("{} {action} · {title}", v.quantity),
            )
        };
        outbox
            .enqueue(&NotificationIntent {
                tag: format!("{kind}-{suffix}"),
                r#type: kind,
                entity_type: "event".into(),
                entity_id: event_id.into(),
                recipient_scope: "event-resource-participants".into(),
                recipient_user_ids: users.clone(),
                title: headline,
                body,
                click_url: "/game".into(),
                icon_url: first_non_blank([text(&event, "imageUrl")])
                    .unwrap_or(logo)
                    .into(),
                badge_url: logo.into(),
                payload,
                created_user: actor.into(),
            })
            .await
            .map_err(|e| mongodb::error::Error::custom(e.to_string()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retained_resource_identities() {
        let state = |manager: &str, user: &str| {
            doc! {
                "assetOwnerUserId":"owner",
                "assetAssignmentIds":{"Supplies":["asset"]},
                "assetSettingsByType":{"Supplies":{"asset":{"addedByUserId":manager}}},
                "supplyContributionEntriesByAssetId":{"asset":[{"_id":"entry","userId":user,"quantity":2}]}
            }
        };
        let stored = state("manager", "contributor");
        let before = stored.get_document("assetAssignmentIds").unwrap();
        let (_, valid) = assignment_removals(&state("other", "contributor"), before, Some(&stored));
        assert!(!valid);
        assert!(matches!(
            supply_changes(&stored, &state("manager", "other")),
            Err(StatusCode::CONFLICT)
        ));
        assert!(supply_changes(&stored, &stored).unwrap().is_empty());
    }
}
