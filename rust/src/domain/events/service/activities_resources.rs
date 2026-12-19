use super::{
    activities_members::{member_id, text},
    event_ownership::normalized_status,
};
use crate::{
    common::dto::shared_dtos::{
        ActivitySubEventResourceReadReceipt, ActivitySubEventResourceReadRequest,
        SubEventSupplyContributionEntry, SubEventSupplyContributionPage,
    },
    domain::{
        access::security::member_policy_facts::event_member_allowed,
        assets::service::assets::referenced_asset_details,
        events::{
            dto::activity_resource_dtos::{
                ActivitySubEventResourceScope, ActivitySubEventResourceState,
            },
            mapper::activity_sub_event_resource::{
                empty_resource_state, entries, resource_contribution, resource_state,
            },
        },
    },
};
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
    error::Result,
};
use myscoutee_base::domain::notifications::{NotificationDelivery, NotificationIntent};
use myscoutee_base::{
    common::{distinct_ids, first_non_blank, iso},
    domain::accounts::{count, profile_strings},
};
use std::collections::{HashMap, HashSet};
use time::OffsetDateTime;
use uuid::Uuid;

const TYPES: [&str; 3] = ["Transport", "Accommodation", "Supplies"];
type Assets = HashMap<String, Document>;
type Organizers = HashMap<String, HashSet<String>>;

pub fn authorization_event_id<'a>(owner: &'a str, sub: &str) -> &'a str {
    let mut root = owner;
    if !sub.is_empty()
        && let Some(i) = root.find(&format!(":{sub}:")).filter(|i| *i > 0)
    {
        root = &root[..i];
    }
    if let Some(i) = root.find(":slot:").filter(|i| *i > 0) {
        root = &root[..i];
    }
    root
}

pub fn scoped_asset_request(row: &Document, owner: &str, sub: &str) -> bool {
    let Ok(booking) = row.get_document("booking") else {
        return false;
    };
    let booked = text(booking, "eventId");
    if owner.is_empty() || sub.is_empty() || booked.is_empty() || sub != text(booking, "subEventId")
    {
        return false;
    }
    let marker = format!(":{sub}:");
    owner == booked
        || !owner.contains(&marker)
            && !booked.contains(&marker)
            && authorization_event_id(owner, sub) == booked
}

pub fn referenced_asset_ids(record: &Document) -> Vec<String> {
    let mut ids = Vec::new();
    for (_, v) in entries(record, "assetAssignmentIds") {
        ids.extend(v.as_array().into_iter().flatten().filter_map(Bson::as_str))
    }
    for (_, v) in entries(record, "assetSettingsByType") {
        if let Some(settings) = v.as_document() {
            ids.extend(settings.keys().map(String::as_str))
        }
    }
    ids.extend(entries(record, "supplyContributionEntriesByAssetId").map(|(id, _)| id.as_str()));
    distinct_ids(ids)
}

pub(super) fn filter_resource_assets(record: &mut Document, keep: impl Fn(&str) -> bool) {
    let mut assignments = Document::new();
    for (kind, v) in entries(record, "assetAssignmentIds") {
        let ids = distinct_ids(v.as_array().into_iter().flatten().filter_map(Bson::as_str))
            .into_iter()
            .filter(|id| keep(id))
            .collect::<Vec<_>>();
        if !ids.is_empty() {
            assignments.insert(kind, ids);
        }
    }
    let mut settings = Document::new();
    for (kind, v) in entries(record, "assetSettingsByType") {
        if let Some(prev) = v.as_document() {
            let mut kept = Document::new();
            for (id, setting) in prev {
                if keep(id) && !matches!(setting, Bson::Null) {
                    kept.insert(id, setting);
                }
            }
            if !kept.is_empty() {
                settings.insert(kind, kept);
            }
        }
    }
    let mut supplies = Document::new();
    for (id, v) in entries(record, "supplyContributionEntriesByAssetId") {
        if keep(id) && v.as_array().is_some_and(|a| !a.is_empty()) {
            supplies.insert(id, v);
        }
    }
    record.insert("assetAssignmentIds", assignments);
    record.insert("assetSettingsByType", settings);
    record.insert("supplyContributionEntriesByAssetId", supplies);
}

// Fetch the organizer-only exclusions for all referenced assets in one query.
pub(super) async fn resource_details(
    db: &Database,
    ids: Vec<String>,
) -> Result<(Assets, Organizers)> {
    let mut assets = Assets::new();
    let mut organizers = Organizers::new();
    if ids.is_empty() {
        return Ok((assets, organizers));
    }
    let mut rows=db.collection::<Document>("assets").find(doc!{"assetId":{"$in":&ids}}).projection(doc!{"assetId":1,"title":1,"capacityTotal":1,"ownerUserId":1,"ownerReleasedAtIso":1,"status":1,"requests._id":1,"requests.id":1,"requests.userId":1,"requests.status":1,"requests.booking.eventId":1,"requests.booking.subEventId":1}).await?;
    while let Some(row) = rows.try_next().await? {
        if !matches!(
            normalized_status(text(&row, "status")).as_str(),
            "B" | "D" | "I" | "T"
        ) {
            assets.insert(text(&row, "assetId").to_owned(), row);
        }
    }
    let mut members=db.collection::<Document>("activityMembers").find(doc!{"ownerType":"asset","ownerId":{"$in":ids},"organizerOnly":true,"status":{"$ne":"D"}}).projection(doc!{"ownerId":1,"userId":1}).await?;
    while let Some(m) = members.try_next().await? {
        organizers
            .entry(text(&m, "ownerId").into())
            .or_default()
            .insert(text(&m, "userId").to_owned());
    }
    Ok((assets, organizers))
}

pub(super) fn resource_metrics(
    record: &Document,
    assets: &Assets,
    excluded: &Organizers,
) -> Document {
    let mut metrics = Document::new();
    let owner = text(record, "ownerId");
    let sub = text(record, "subEventId");
    let empty = Document::new();
    for kind in TYPES {
        let settings = record
            .get_document("assetSettingsByType")
            .and_then(|s| s.get_document(kind))
            .unwrap_or(&empty);
        let assignments = record.get_document("assetAssignmentIds").unwrap_or(&empty);
        let assigned = profile_strings(assignments, kind);
        let mut ids = distinct_ids(assigned.iter().map(String::as_str));
        if ids.is_empty() {
            ids.extend(settings.keys().cloned())
        }
        let (mut accepted, mut pending, mut minimum, mut maximum) = (0_i64, 0_i64, 0_i64, 0_i64);
        for id in ids {
            let setting = settings.get_document(&id).unwrap_or(&empty);
            let asset = assets.get(&id).unwrap_or(&empty);
            minimum += count(setting, "capacityMin");
            let cap = if asset
                .get("capacityTotal")
                .is_none_or(|v| matches!(v, Bson::Null))
            {
                count(setting, "capacityMax")
            } else {
                count(asset, "capacityTotal")
            };
            maximum += cap.saturating_mul(count(setting, "quantity").max(1));
            if kind == "Supplies" {
                continue;
            }
            let manager = text(setting, "addedByUserId");
            let organizer = |uid: &str| excluded.get(&id).is_some_and(|users| users.contains(uid));
            let mut managed = false;
            let mut states = HashMap::new();
            for req in asset
                .get_array("requests")
                .into_iter()
                .flatten()
                .filter_map(Bson::as_document)
            {
                if !scoped_asset_request(req, owner, sub) {
                    continue;
                }
                let status = text(req, "status").to_ascii_lowercase();
                let uid = text(req, "userId");
                if !matches!(status.as_str(), "pending" | "accepted") {
                    continue;
                }
                managed |= manager == uid;
                if status == "accepted" && organizer(uid) {
                    continue;
                }
                if let Some(identity) = first_non_blank([&member_id(req), text(req, "id"), uid]) {
                    *states.entry(identity.to_owned()).or_insert(false) |= status == "accepted";
                }
            }
            for active in states.values() {
                if *active { accepted += 1 } else { pending += 1 }
            }
            if !manager.is_empty()
                && !managed
                && !organizer(manager)
                && manager == text(asset, "ownerUserId")
                && text(asset, "ownerReleasedAtIso").is_empty()
            {
                accepted += 1
            }
        }
        if kind == "Supplies" {
            for (_, v) in entries(record, "supplyContributionEntriesByAssetId") {
                for entry in v
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Bson::as_document)
                {
                    accepted += count(entry, "quantity")
                }
            }
        }
        metrics.insert(kind,doc!{"accepted":accepted as i32,"pending":pending as i32,"capacityMin":minimum as i32,"capacityMax":maximum.max(minimum) as i32});
    }
    metrics
}

// The same assigned asset can occur in records belonging to multiple owners.
fn aggregate_resource_metrics(records: &[Document]) -> Document {
    let mut totals = Document::new();
    let empty = Document::new();
    for kind in TYPES {
        let mut capacities = HashMap::<String, (i64, i64)>::new();
        let mut supplies = HashMap::new();
        let (mut accepted, mut pending, mut minimum, mut maximum) = (0_i64, 0_i64, 0_i64, 0_i64);
        for row in records {
            let m = row
                .get_document("resourceMetricsByType")
                .and_then(|d| d.get_document(kind))
                .unwrap_or(&empty);
            accepted += count(m, "accepted");
            pending += count(m, "pending");
            let min = count(m, "capacityMin");
            minimum += min;
            maximum += min.max(count(m, "capacityMax"));
            let settings = row
                .get_document("assetSettingsByType")
                .and_then(|d| d.get_document(kind))
                .unwrap_or(&empty);
            for id in profile_strings(
                row.get_document("assetAssignmentIds").unwrap_or(&empty),
                kind,
            ) {
                let setting = settings.get_document(&id).unwrap_or(&empty);
                let cap = capacities.entry(id).or_default();
                cap.0 = cap.0.max(count(setting, "capacityMin"));
                cap.1 = cap.1.max(
                    count(setting, "capacityMax").saturating_mul(count(setting, "quantity").max(1)),
                );
            }
            if kind == "Supplies" {
                for (id, v) in entries(row, "supplyContributionEntriesByAssetId") {
                    if id.is_empty() {
                        continue;
                    }
                    for (index, item) in v
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Bson::as_document)
                        .enumerate()
                    {
                        let entry = first_non_blank([text(item, "id"), &member_id(item)])
                            .map(str::to_owned)
                            .unwrap_or_else(|| format!("{}:{index}", text(row, "recordId")));
                        supplies
                            .entry((id, entry))
                            .or_insert_with(|| count(item, "quantity"));
                    }
                }
            }
        }
        if !capacities.is_empty() {
            minimum = capacities.values().map(|v| v.0).sum();
            maximum = capacities.values().map(|v| v.1).sum();
            if kind == "Supplies" {
                accepted = supplies.values().sum()
            }
        }
        totals.insert(kind,doc!{"accepted":accepted as i32,"pending":pending as i32,"capacityMin":minimum as i32,"capacityMax":maximum.max(minimum) as i32});
    }
    totals
}

pub(super) fn resource_scope(owner: &str, sub: &str) -> Document {
    doc! {"ownerId":owner,"subEventId":sub,"status":{"$ne":"D"}}
}

pub(super) async fn update_resource_counters(
    db: &Database,
    owner: &str,
    sub: &str,
) -> Result<Document> {
    if owner.is_empty() || sub.is_empty() || owner.contains(":slot:") || owner.contains(":group:") {
        return Ok(Document::new());
    }
    let records: Vec<Document> = db
        .collection::<Document>("activityResources")
        .find(resource_scope(owner, sub))
        .await?
        .try_collect()
        .await?;
    let totals = aggregate_resource_metrics(&records);
    let mut pending = 0;
    let mut fields = Document::new();
    for (kind, prefix) in TYPES.into_iter().zip(["cars", "accommodation", "supplies"]) {
        let Ok(metric) = totals.get_document(kind) else {
            continue;
        };
        pending += count(metric, "pending");
        for key in ["accepted", "pending", "capacityMin", "capacityMax"] {
            fields.insert(
                format!("{prefix}{}{}", key[..1].to_ascii_uppercase(), &key[1..]),
                count(metric, key) as i32,
            );
        }
    }
    let main = sub == format!("main-event:{owner}");
    if !main {
        let members = super::activities_members::member_snapshot(
            db,
            "subEvent",
            &format!("{owner}:{sub}"),
            false,
        )
        .await?;
        fields.insert("membersAccepted", count(&members, "acceptedMembers") as i32);
        fields.insert("membersPending", count(&members, "pendingMembers") as i32);
    }
    let events = db.collection::<Document>("events");
    let mut docs = events
        .find(doc! {"sourceId":owner})
        .projection(doc! {"subEvents":1,"activity":1})
        .await?;
    let mut changed = false;
    while let Some(mut event) = docs.try_next().await? {
        let mut filter = doc! {"_id":event.get("_id"),"sourceId":owner};
        let Ok(items) = event.get_array_mut("subEvents") else {
            continue;
        };
        let mut matched = false;
        let mut activity = 0;
        let mut set = Document::new();
        for (i, v) in items.iter_mut().enumerate() {
            let Some(item) = v.as_document_mut() else {
                continue;
            };
            if text(item, "id") == sub {
                matched = true;
                filter.insert(format!("subEvents.{i}.id"), sub);
                for (key, value) in &fields {
                    set.insert(format!("subEvents.{i}.{key}"), value);
                    item.insert(key, value);
                }
            }
            if item.get_bool("optional") == Ok(true) {
                activity += count(item, "membersPending")
            }
            for key in [
                "carsPending",
                "accommodationPending",
                "suppliesPending",
                "groupsPending",
            ] {
                activity += count(item, key);
            }
        }
        if !matched && main {
            activity += pending
        }
        set.insert("activity", activity as i32);
        changed |= events
            .update_one(filter, doc! {"$set":set})
            .await?
            .modified_count
            > 0;
    }
    if changed {
        super::event_slot_read_model::refresh_event_slots(db, owner).await?;
    }
    Ok(if records.is_empty() {
        Document::new()
    } else {
        totals
    })
}

pub(super) fn take_child(parent: &mut Document, key: &str) -> Document {
    match parent.remove(key) {
        Some(Bson::Document(d)) => d,
        _ => Document::new(),
    }
}
fn set_child(parent: &mut Document, key: &str, child: Document) {
    if !child.is_empty() {
        parent.insert(key, child);
    }
}
fn update_group_metrics(
    runtime: &mut Document,
    group: &str,
    owner: &str,
    actor: &str,
    now: &str,
    next: Option<&Document>,
    mark_read: bool,
) -> bool {
    let mut metrics = take_child(runtime, "groupResourceMetricsByAssetOwnerId");
    let mut owners = take_child(&mut metrics, group);
    let Some(previous) = owners
        .remove(owner)
        .and_then(|v| {
            if let Bson::Document(d) = v {
                Some(d)
            } else {
                None
            }
        })
        .or_else(|| next.map(|_| Document::new()))
    else {
        return false;
    };
    let empty = Document::new();
    let changed: Vec<&str> = if let Some(current) = next {
        owners.insert(owner, current);
        TYPES
            .into_iter()
            .filter(|kind| {
                let old = previous.get_document(*kind).unwrap_or(&empty);
                let new = current.get_document(*kind).unwrap_or(&empty);
                ["accepted", "pending", "capacityMin", "capacityMax"]
                    .iter()
                    .any(|key| count(old, key) != count(new, key))
            })
            .collect()
    } else {
        previous.keys().map(String::as_str).collect()
    };
    set_child(&mut metrics, group, owners);
    runtime.insert("groupResourceMetricsByAssetOwnerId", metrics);
    let mut reads = take_child(runtime, "groupResourceReadAtByUserId");
    if !changed.is_empty() {
        let mut users = take_child(&mut reads, group);
        let uids: Vec<_> = users.keys().cloned().collect();
        for uid in uids {
            let mut kinds = take_child(&mut users, &uid);
            for kind in &changed {
                kinds.remove(*kind);
            }
            set_child(&mut users, &uid, kinds);
        }
        if mark_read && !actor.is_empty() && next.is_some() {
            let mut kinds = take_child(&mut users, actor);
            for kind in changed {
                kinds.insert(kind, now);
            }
            set_child(&mut users, actor, kinds);
        }
        set_child(&mut reads, group, users);
    }
    runtime.insert("groupResourceReadAtByUserId", reads);
    true
}

pub(super) fn stage_metadata(
    patch: &mut Document,
    runtime: &Document,
    root: &str,
    sub: &str,
    actor: &str,
    now: &str,
) {
    patch.insert("status", "A");
    patch.insert("recordId", format!("{root}:{sub}"));
    if text(runtime, "syncKey").is_empty() {
        patch.insert("syncKey", Uuid::new_v4().to_string());
    }
    patch.insert(
        "createdDate",
        first_non_blank([text(runtime, "createdDate"), now]),
    );
    patch.insert(
        "createdUser",
        first_non_blank([text(runtime, "createdUser"), actor]).unwrap_or_default(),
    );
}

async fn persist_group_metrics(
    db: &Database,
    record: &Document,
    actor: &str,
    now: &str,
    mark_read: bool,
) -> Result<Document> {
    let next = record
        .get_document("resourceMetricsByType")
        .ok()
        .filter(|_| text(record, "status") != "D");
    let sub = text(record, "subEventId");
    let owner = text(record, "assetOwnerUserId");
    let Some((root, group)) = text(record, "ownerId").split_once(&format!(":{sub}:")) else {
        return Ok(next.cloned().unwrap_or_default());
    };
    if [root, group, sub, owner].contains(&"") {
        return Ok(next.cloned().unwrap_or_default());
    }
    let collection = db.collection::<Document>("activitySubEventStageRuntime");
    let scope = doc! {"ownerId":root,"subEventId":sub};
    for _ in 0..3 {
        let current = collection.find_one(scope.clone()).await?;
        if current.is_none() && next.is_none() {
            return Ok(next.cloned().unwrap_or_default());
        }
        let mut runtime = current.unwrap_or_else(|| scope.clone());
        if !update_group_metrics(&mut runtime, group, owner, actor, now, next, mark_read) {
            return Ok(next.cloned().unwrap_or_default());
        }
        let totals = if next.is_some() {
            let groups: Vec<Document> = runtime
                .get_document("groupResourceMetricsByAssetOwnerId")
                .and_then(|d| d.get_document(group))
                .into_iter()
                .flat_map(|d| d.values())
                .map(|v| doc! {"resourceMetricsByType":v})
                .collect();
            aggregate_resource_metrics(&groups)
        } else {
            Document::new()
        };
        let mut patch = doc! {"groupResourceMetricsByAssetOwnerId":runtime.remove("groupResourceMetricsByAssetOwnerId"),"groupResourceReadAtByUserId":runtime.remove("groupResourceReadAtByUserId"),"updatedUser":actor,"updatedDate":now};
        if next.is_some() {
            stage_metadata(&mut patch, &runtime, root, sub, actor, now);
        }
        if let Some(id) = runtime.get("_id") {
            if collection
                .update_one(
                    doc! {"_id":id,"updatedDate":runtime.get("updatedDate")},
                    doc! {"$set":patch},
                )
                .await?
                .matched_count
                == 0
            {
                continue;
            }
        } else {
            runtime.extend(patch);
            if let Err(e) = collection.insert_one(runtime).await {
                if matches!(e.kind.as_ref(),mongodb::error::ErrorKind::Write(mongodb::error::WriteFailure::WriteError(w)) if w.code==11000)
                {
                    continue;
                }
                return Err(e);
            }
        }
        super::activity_tournament_group_counter::sync_tournament_parent(db, root, sub).await?;
        return Ok(totals);
    }
    Err(mongodb::error::Error::custom(
        "tournament resource metrics changed concurrently",
    ))
}

async fn save_resource_snapshot(
    db: &Database,
    record: &mut Document,
    ids: Vec<String>,
    actor: &str,
    now: &str,
    delete_empty: bool,
) -> Result<()> {
    let (assets, excluded) = resource_details(db, ids).await?;
    filter_resource_assets(record, |id| assets.contains_key(id));
    let metrics = resource_metrics(record, &assets, &excluded);
    write_resource_snapshot(db, record, metrics, actor, now, delete_empty, false)
        .await
        .map(|_| ())
}
pub(super) async fn write_resource_snapshot(
    db: &Database,
    record: &mut Document,
    metrics: Document,
    actor: &str,
    now: &str,
    delete_empty: bool,
    replace: bool,
) -> Result<Document> {
    let mut patch = doc! {"resourceMetricsByType":metrics,"updatedDate":now,"updatedUser":first_non_blank([actor,text(record,"updatedUser"),text(record,"assetOwnerUserId")]).unwrap_or_default()};
    for key in [
        "assetAssignmentIds",
        "assetSettingsByType",
        "supplyContributionEntriesByAssetId",
    ] {
        patch.insert(key, record.get(key));
    }
    if text(record, "status") == "D" || delete_empty && referenced_asset_ids(record).is_empty() {
        patch.insert("status", "D");
    }
    if replace {
        for key in [
            "syncKey",
            "recordId",
            "ownerKey",
            "createdDate",
            "createdUser",
        ] {
            patch.insert(key, record.get(key));
        }
        if !patch.contains_key("status") {
            patch.insert("status", "A");
        }
        patch.insert("updatedUser", text(record, "assetOwnerUserId"));
    }
    if !record.contains_key("_id") {
        record.insert("_id", mongodb::bson::oid::ObjectId::new());
        record.extend(patch);
        db.collection::<Document>("activityResources")
            .insert_one(&*record)
            .await?;
        return persist_group_metrics(db, record, actor, now, replace).await;
    }
    let mut filter = resource_scope(text(record, "ownerId"), text(record, "subEventId"));
    filter.insert("_id", record.get("_id"));
    filter.insert("updatedDate", record.get("updatedDate"));
    if db
        .collection::<Document>("activityResources")
        .update_one(filter, doc! {"$set":&patch})
        .await?
        .matched_count
        == 0
    {
        return Err(mongodb::error::Error::custom(
            "resource assignment changed concurrently",
        ));
    }
    record.extend(patch);
    persist_group_metrics(db, record, actor, now, replace).await
}

pub async fn refresh_resource_metrics_for_scope(
    db: &Database,
    owner: &str,
    sub: &str,
    actor: &str,
) -> Result<()> {
    if owner.is_empty() || sub.is_empty() {
        return Ok(());
    }
    let mut records = db
        .collection::<Document>("activityResources")
        .find(resource_scope(owner, sub))
        .await?;
    let now = iso(OffsetDateTime::now_utc());
    while let Some(mut record) = records.try_next().await? {
        let ids = referenced_asset_ids(&record);
        save_resource_snapshot(db, &mut record, ids, actor, &now, false).await?;
    }
    update_resource_counters(db, owner, sub).await.map(|_| ())
}

fn assignment_manager(record: &Document, id: &str, actor: &str) -> bool {
    !actor.is_empty()
        && !id.is_empty()
        && entries(record, "assetSettingsByType").any(|(_, v)| {
            v.as_document()
                .and_then(|d| d.get_document(id).ok())
                .is_some_and(|s| text(s, "addedByUserId") == actor)
        })
}

pub async fn remove_cancelled_borrow_assignment(
    db: &Database,
    owner: &str,
    sub: &str,
    asset_id: &str,
    borrower: &str,
    actor: &str,
) -> Result<()> {
    if asset_id.is_empty() || borrower.is_empty() {
        return Ok(());
    }
    let mut records = db
        .collection::<Document>("activityResources")
        .find(resource_scope(owner, sub))
        .await?;
    let now = iso(OffsetDateTime::now_utc());
    while let Some(mut record) = records.try_next().await? {
        if !assignment_manager(&record, asset_id, borrower) {
            continue;
        }
        let mut ids = referenced_asset_ids(&record);
        ids.retain(|id| id != asset_id);
        if ids.is_empty() {
            record.insert("status", "D");
        }
        save_resource_snapshot(db, &mut record, ids, actor, &now, false).await?;
    }
    Ok(())
}

pub async fn event_resource_records(db: &Database, event: &str) -> Result<Vec<Document>> {
    if event.is_empty() {
        return Ok(Vec::new());
    }
    db.collection::<Document>("activityResources")
        .find(runtime_owner_query(event))
        .await?
        .try_collect()
        .await
}

pub(super) fn runtime_owner_query(event: &str) -> Document {
    let literal = super::activity_tournament_group_counter::literal(event);
    doc! {"ownerId":{"$regex":format!("^{literal}(?:$|:)")},"status":{"$ne":"D"}}
}

fn supply_manager<'a>(entries: &'a [Document], fallback: &'a str) -> &'a str {
    entries
        .iter()
        .filter_map(|row| {
            let uid = text(row, "userId");
            let at = myscoutee_base::common::parse_exact_instant(text(row, "addedAtIso"))
                .map(|d| d.unix_timestamp_nanos().div_euclid(1_000_000))
                .unwrap_or(i128::MAX);
            (!uid.is_empty()).then_some((at, uid))
        })
        .min()
        .map(|(_, id)| id)
        .unwrap_or(fallback)
}

fn cleanup_managers(record: &mut Document, users: &[String]) -> (Vec<String>, bool) {
    let mut assignments = take_child(record, "assetAssignmentIds");
    let mut settings = take_child(record, "assetSettingsByType");
    let mut supplies = take_child(record, "supplyContributionEntriesByAssetId");
    let fallback = text(record, "assetOwnerUserId");
    let mut removed = Vec::new();
    let mut changed = false;
    for kind in TYPES {
        let mut by_id = take_child(&mut settings, kind);
        let mut ids = profile_strings(&assignments, kind);
        let mut candidates = ids.clone();
        candidates.extend(by_id.keys().cloned());
        if kind == "Supplies" {
            candidates.extend(supplies.keys().cloned());
        }
        for id in distinct_ids(candidates.iter().map(String::as_str)) {
            let setting = by_id.get_document(&id).ok();
            let manager = setting
                .map(|s| text(s, "addedByUserId"))
                .filter(|s| !s.is_empty())
                .unwrap_or(fallback);
            if !users.iter().any(|uid| uid == manager) {
                continue;
            }
            changed = true;
            if kind == "Supplies" {
                let remaining: Vec<_> = supplies
                    .get_array(&id)
                    .into_iter()
                    .flatten()
                    .filter_map(Bson::as_document)
                    .filter(|v| {
                        count(v, "quantity") > 0 && !users.iter().any(|u| u == text(v, "userId"))
                    })
                    .cloned()
                    .collect();
                if !remaining.is_empty() {
                    let mut next = setting.cloned().unwrap_or_else(|| {
                        let total =
                            remaining.iter().map(|v| count(v, "quantity")).sum::<i64>() as i32;
                        doc! {"capacityMin":0,"capacityMax":total,"quantity":total}
                    });
                    next.insert("addedByUserId", supply_manager(&remaining, fallback));
                    if next.get_array("routes").is_err() {
                        next.insert("routes", Bson::Array(Vec::new()));
                    }
                    if next.get_bool("routeEnabled").is_err() {
                        next.insert("routeEnabled", !profile_strings(&next, "routes").is_empty());
                    }
                    if !ids.contains(&id) {
                        ids.push(id.clone());
                    }
                    supplies.insert(&id, remaining);
                    by_id.insert(&id, next);
                    continue;
                }
                supplies.remove(&id);
            } else if !removed.contains(&id) {
                removed.push(id.clone());
            }
            by_id.remove(&id);
            ids.retain(|v| v != &id);
        }
        set_child(&mut settings, kind, by_id);
        if ids.is_empty() {
            assignments.remove(kind);
        } else {
            assignments.insert(kind, ids);
        }
    }
    record.insert("assetAssignmentIds", assignments);
    record.insert("assetSettingsByType", settings);
    record.insert("supplyContributionEntriesByAssetId", supplies);
    (removed, changed)
}

pub async fn cleanup_managed_resources(
    db: &Database,
    record: &mut Document,
    users: &[String],
    actor: &str,
    now: &str,
    outbox: &impl NotificationDelivery,
) -> Result<Option<Vec<String>>> {
    let before = record
        .get_document("assetAssignmentIds")
        .cloned()
        .unwrap_or_default();
    let (removed, changed) = cleanup_managers(record, users);
    if !changed {
        return Ok(None);
    }
    let ids = referenced_asset_ids(record);
    save_resource_snapshot(db, record, ids, actor, now, true).await?;
    notify_assignment_removals(db, outbox, record, &before, actor, now).await?;
    Ok(Some(removed))
}

async fn resource_member_owner(
    db: &Database,
    owner: &str,
    sub: &str,
) -> Result<(&'static str, String)> {
    let room = format!("random-room:{owner}");
    let (mut kind, mut id) = ("event", authorization_event_id(owner, sub));
    if let Some((root, group)) = owner.split_once(&format!(":{sub}:"))
        && !root.is_empty()
        && !group.is_empty()
    {
        (kind, id) = ("group", group);
        for candidate in [("event", room.as_str()), ("group", owner)] {
            if db
                .collection::<Document>("activityMembers")
                .find_one(doc! {"ownerType":candidate.0,"ownerId":candidate.1})
                .projection(doc! {"_id":1})
                .await?
                .is_some()
            {
                (kind, id) = candidate;
                break;
            }
        }
    }
    Ok((kind, id.to_owned()))
}

pub(super) async fn resource_participants(
    db: &Database,
    owner: &str,
    sub: &str,
) -> Result<Vec<String>> {
    let (kind, id) = resource_member_owner(db, owner, sub).await?;
    let snapshot = super::activities_members::member_snapshot(db, kind, &id, false).await?;
    Ok(profile_strings(&snapshot, "acceptedMemberUserIds"))
}

pub(super) fn resource_manager<'a>(record: &'a Document, kind: &str, id: &str) -> &'a str {
    let manager = record
        .get_document("assetSettingsByType")
        .and_then(|d| d.get_document(kind))
        .and_then(|d| d.get_document(id))
        .map(|d| text(d, "addedByUserId"))
        .unwrap_or_default();
    if manager.is_empty() {
        text(record, "assetOwnerUserId")
    } else {
        manager
    }
}

// Automatic cleanup can transfer an assignment. A replacement must preserve its manager.
pub(super) fn assignment_removals(
    record: &Document,
    before: &Document,
    previous: Option<&Document>,
) -> (Vec<(String, &'static str)>, bool) {
    let mut removed = Vec::new();
    for kind in TYPES {
        let kept = record
            .get_document("assetAssignmentIds")
            .map(|d| profile_strings(d, kind))
            .unwrap_or_default();
        for id in distinct_ids(profile_strings(before, kind).iter().map(String::as_str)) {
            if !kept.contains(&id) {
                removed.push((id, kind));
            } else if let Some(old) = previous
                && resource_manager(old, kind, &id) != resource_manager(record, kind, &id)
            {
                return (Vec::new(), false);
            }
        }
    }

    (removed, true)
}
pub(super) async fn resource_event(db: &Database, event_id: &str) -> Result<Document> {
    let event = db
        .collection::<Document>("events")
        .find_one(doc! {"sourceId":event_id})
        .projection(doc! {"title":1,"imageUrl":1})
        .await?
        .unwrap_or_default();

    Ok(event)
}
pub(super) async fn notify_assignment_removals(
    db: &Database,
    outbox: &impl NotificationDelivery,
    record: &Document,
    before: &Document,
    actor: &str,
    now: &str,
) -> Result<()> {
    let (removed, _) = assignment_removals(record, before, None);
    notify_removed_assets(db, outbox, record, removed, actor, now).await
}

pub(super) async fn notify_removed_assets(
    db: &Database,
    outbox: &impl NotificationDelivery,
    record: &Document,
    removed: Vec<(String, &'static str)>,
    actor: &str,
    now: &str,
) -> Result<()> {
    if removed.is_empty() {
        return Ok(());
    }
    let (assets, _) =
        resource_details(db, removed.iter().map(|(id, _)| id.clone()).collect()).await?;
    let owner = text(record, "ownerId");
    let sub = text(record, "subEventId");
    let event_id = authorization_event_id(owner, sub);

    let event = resource_event(db, event_id).await?;
    let mut participants = resource_participants(db, owner, sub).await?;
    participants.push(text(record, "assetOwnerUserId").into());
    let empty = Document::new();
    for (id, kind) in removed {
        let asset = assets.get(&id).unwrap_or(&empty);
        let scoped = asset
            .get_array("requests")
            .into_iter()
            .flatten()
            .filter_map(Bson::as_document)
            .filter(|r| {
                scoped_asset_request(r, owner, sub)
                    && matches!(
                        text(r, "status").to_ascii_lowercase().as_str(),
                        "pending" | "accepted"
                    )
            })
            .map(|r| text(r, "userId"));
        let users = distinct_ids(
            participants
                .iter()
                .map(String::as_str)
                .chain(scoped)
                .filter(|u| *u != actor),
        );
        if users.is_empty() {
            continue;
        }
        let title = first_non_blank([text(asset, "title")]).unwrap_or("Asset");
        let payload = [
            ("eventId", event_id),
            (
                "eventTitle",
                first_non_blank([text(&event, "title")]).unwrap_or("Event"),
            ),
            ("ownerId", owner),
            ("subEventId", sub),
            ("assetId", id.as_str()),
            ("assetTitle", title),
            ("resourceType", kind),
            ("removedAtIso", now),
            ("notification_tone", "info"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
        outbox
            .enqueue(&NotificationIntent {
                r#type: "event-asset-assignment-removed".into(),
                entity_type: "event".into(),
                entity_id: event_id.into(),
                recipient_scope: "asset-members".into(),
                recipient_user_ids: users,
                title: "Asset assignment removed".into(),
                body: format!("Assignment ended · {title}"),
                click_url: "/game".into(),
                icon_url: first_non_blank([text(&event, "imageUrl")])
                    .unwrap_or("/assets/logo/heart.webp")
                    .into(),
                badge_url: "/assets/logo/heart.webp".into(),
                tag: format!("event-asset-assignment-removed-{owner}-{sub}-{id}-{now}"),
                payload,
                created_user: actor.into(),
            })
            .await
            .map_err(|e| mongodb::error::Error::custom(e.to_string()))?;
    }
    Ok(())
}

pub async fn refresh_resource_projections(
    db: &Database,
    scopes: &[(String, String)],
) -> Result<()> {
    for (owner, sub) in scopes {
        update_resource_counters(db, owner, sub).await?;
    }
    for owner in distinct_ids(scopes.iter().map(|(owner, _)| owner.as_str())) {
        super::activities_members::refresh_event_members(db, &owner, true).await?;
    }
    Ok(())
}

pub(super) async fn resource_access(
    db: &Database,
    user: &Document,
    owner: &str,
    sub: &str,
) -> std::result::Result<(), StatusCode> {
    if owner.is_empty() || sub.is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }
    if !event_member_allowed(
        db,
        "resource.assign.subject",
        authorization_event_id(owner, sub),
        user,
    )
    .await
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
    {
        return Err(StatusCode::FORBIDDEN);
    }
    Ok(())
}

pub(super) async fn require_resource_group_member(
    db: &Database,
    owner: &str,
    sub: &str,
    uid: &str,
) -> std::result::Result<(), StatusCode> {
    let (kind, id) = resource_member_owner(db, owner, sub)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let (accepted, _) =
        crate::domain::access::security::member_policy_facts::participation(db, kind, &id, uid)
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    if !accepted {
        return Err(StatusCode::FORBIDDEN);
    }
    Ok(())
}

pub async fn mark_resource_read(
    db: &Database,
    user: &Document,
    q: ActivitySubEventResourceReadRequest,
) -> std::result::Result<ActivitySubEventResourceReadReceipt, StatusCode> {
    let owner = q.owner_id.trim();
    let sub = q.sub_event_id.trim();
    let uid = text(user, "userId");
    let (root, group) = owner
        .split_once(&format!(":{sub}:"))
        .map(|(r, g)| (r.trim(), g.trim()))
        .ok_or(StatusCode::BAD_REQUEST)?;
    let kind = TYPES
        .into_iter()
        .find(|k| k.eq_ignore_ascii_case(q.resource_type.trim()))
        .ok_or(StatusCode::BAD_REQUEST)?;
    if root.is_empty()
        || group.is_empty()
        || sub.is_empty()
        || group.contains(['.', '$', '\0'])
        || uid.contains(['.', '$', '\0'])
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    if uid.is_empty() {
        return Err(StatusCode::UNAUTHORIZED);
    }
    resource_access(db, user, owner, sub).await?;
    require_resource_group_member(db, owner, sub, uid).await?;
    let now = iso(OffsetDateTime::now_utc());
    let path = format!("groupResourceReadAtByUserId.{group}.{uid}.{kind}");
    let result = db
        .collection::<Document>("activitySubEventStageRuntime")
        .update_one(
            resource_scope(root, sub),
            doc! {"$set":{path:&now,"updatedDate":&now,"updatedUser":uid}},
        )
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    if result.matched_count == 0 {
        return Err(StatusCode::NOT_FOUND);
    }
    Ok(ActivitySubEventResourceReadReceipt {
        owner_id: owner.into(),
        sub_event_id: sub.into(),
        group_id: group.into(),
        resource_type: kind.into(),
        user_id: uid.into(),
        read_at_iso: now,
    })
}

pub async fn supply_contributions(
    db: &Database,
    user: &Document,
    owner: &str,
    sub: &str,
    asset: &str,
    page: i32,
    size: i32,
) -> std::result::Result<SubEventSupplyContributionPage, StatusCode> {
    let mut result = SubEventSupplyContributionPage {
        items: Vec::new(),
        page: page.max(0),
        page_size: size.clamp(1, 60),
        total: 0,
    };
    if asset.is_empty() {
        return Ok(result);
    }
    resource_access(db, user, owner, sub).await?;
    let storage = |_| StatusCode::SERVICE_UNAVAILABLE;
    let mut records = db
        .collection::<Document>("activityResources")
        .find(resource_scope(owner, sub))
        .projection(doc! {"supplyContributionEntriesByAssetId":1})
        .await
        .map_err(storage)?;
    let mut entries = Vec::new();
    while let Some(record) = records.try_next().await.map_err(storage)? {
        if let Ok(values) = record
            .get_document("supplyContributionEntriesByAssetId")
            .and_then(|m| m.get_array(asset))
        {
            entries.extend(values.iter().filter_map(Bson::as_document).cloned());
        }
    }
    entries.sort_by(|a, b| text(b, "addedAtIso").cmp(text(a, "addedAtIso")));
    result.total = entries.len();
    let start = (result.page as usize)
        .saturating_mul(result.page_size as usize)
        .min(result.total);
    let entries = &entries[start..result.total.min(start + result.page_size as usize)];
    let ids = distinct_ids(entries.iter().map(|e| text(e, "userId")));
    let profiles = super::member_directory::profiles(
        db,
        ids,
        doc! {"name":1,"initials":1,"gender":1,"age":1,"city":1},
    )
    .await
    .map_err(storage)?;
    let empty = Document::new();
    for entry in entries {
        let item = resource_contribution(entry);
        let p = profiles.get(&item.user_id).unwrap_or(&empty);
        result.items.push(SubEventSupplyContributionEntry {
            name: Some(text(p, "name").into()),
            initials: Some(text(p, "initials").into()),
            gender: Some(text(p, "gender").into()),
            age: Some(count(p, "age")),
            city: Some(text(p, "city").into()),
            ..item
        });
    }
    Ok(result)
}

pub async fn resource_states(
    db: &Database,
    user: &Document,
    owner: &str,
    sub: &str,
    asset_owner: Option<&str>,
) -> std::result::Result<Vec<ActivitySubEventResourceState>, StatusCode> {
    // An absent state for the caller is empty even after a rejected assignment.
    let own = asset_owner.is_some_and(|uid| !uid.is_empty() && uid == text(user, "userId"))
        && !owner.is_empty()
        && !sub.is_empty();
    if !own {
        resource_access(db, user, owner, sub).await?;
    }
    let mut query = resource_scope(owner, sub);
    if let Some(uid) = asset_owner {
        if uid.is_empty() {
            return Ok(vec![]);
        }
        query.insert("assetOwnerUserId", uid);
    }
    let storage = |_| StatusCode::SERVICE_UNAVAILABLE;
    let mut rows: Vec<Document> = db
        .collection("activityResources")
        .find(query)
        .await
        .map_err(storage)?
        .try_collect()
        .await
        .map_err(storage)?;
    if own {
        if rows.is_empty() {
            return Ok(vec![]);
        }
        resource_access(db, user, owner, sub).await?;
    }
    rows.sort_by(|a, b| text(a, "assetOwnerUserId").cmp(text(b, "assetOwnerUserId")));
    let mut indices: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, row) in rows.iter().enumerate() {
        for id in referenced_asset_ids(row) {
            indices.entry(id).or_default().push(i)
        }
    }
    let details =
        referenced_asset_details(db, text(user, "userId"), indices.keys().cloned().collect())
            .await
            .map_err(storage)?;
    let mut cards = vec![vec![]; rows.len()];
    for detail in details {
        if let Some((last, rest)) = indices.get(&detail.id).and_then(|v| v.split_last()) {
            for &i in rest {
                cards[i].push(detail.clone())
            }
            cards[*last].push(detail);
        }
    }
    Ok(rows
        .iter()
        .zip(cards)
        .map(|(row, cards)| resource_state(row, cards))
        .collect())
}

pub async fn query_resource_scope(
    db: &Database,
    user: &Document,
    owner: &str,
    sub: &str,
) -> std::result::Result<ActivitySubEventResourceScope, StatusCode> {
    let visible_states = resource_states(db, user, owner, sub, None).await?;
    let viewer = text(user, "userId");
    let viewer_state = visible_states
        .iter()
        .find(|state| state.asset_owner_user_id == viewer)
        .cloned()
        .unwrap_or_else(|| empty_resource_state(owner, sub, viewer));
    Ok(ActivitySubEventResourceScope {
        viewer_state,
        visible_states,
    })
}

pub async fn remove_assignment(
    db: &Database,
    user: &Document,
    q: crate::common::dto::shared_dtos::ActivitySubEventAssetRemovalRequest,
    outbox: &impl NotificationDelivery,
) -> Result<Option<ActivitySubEventResourceState>> {
    let actor = text(user, "userId");
    let (owner, sub, id) = (q.owner_id.trim(), q.sub_event_id.trim(), q.asset_id.trim());
    if [actor, owner, sub, id].contains(&"") {
        return Ok(None);
    }
    let mut rows = db
        .collection::<Document>("activityResources")
        .find(resource_scope(owner, sub))
        .await?;
    while let Some(mut record) = rows.try_next().await? {
        if !assignment_manager(&record, id, actor) {
            continue;
        }
        let before = record
            .get_document("assetAssignmentIds")
            .cloned()
            .unwrap_or_default();
        filter_resource_assets(&mut record, |key| key != id);
        let ids = referenced_asset_ids(&record);
        let cards = referenced_asset_details(db, actor, ids.clone()).await?;
        let (assets, excluded) = resource_details(db, ids).await?;
        let metrics = resource_metrics(&record, &assets, &excluded);
        let now = iso(OffsetDateTime::now_utc());
        let group =
            write_resource_snapshot(db, &mut record, metrics, actor, &now, true, false).await?;
        notify_assignment_removals(db, outbox, &record, &before, actor, &now).await?;
        crate::domain::assets::service::asset_requests::delete_assignment_scope_requests(
            db,
            text(&record, "assetOwnerUserId"),
            &[id.to_owned()],
            owner,
            sub,
            actor,
            &now,
        )
        .await?;
        let totals = update_resource_counters(db, owner, sub).await?;
        super::activities_members::refresh_event_members(db, owner, true).await?;
        record.insert(
            "resourceMetricsByType",
            if totals.is_empty() { group } else { totals },
        );
        return Ok(Some(resource_state(&record, cards)));
    }
    Ok(None)
}

pub async fn remove_asset_from_resource_assignments(
    db: &Database,
    id: &str,
    actor: &str,
    now: &str,
) -> Result<()> {
    if id.is_empty() {
        return Ok(());
    }
    let mut refs = vec![doc! {format!("supplyContributionEntriesByAssetId.{id}"):{"$exists":true}}];
    for kind in TYPES {
        refs.push(doc! {format!("assetAssignmentIds.{kind}"):id});
        refs.push(doc! {format!("assetSettingsByType.{kind}.{id}"):{"$exists":true}});
    }
    let mut records = db
        .collection::<Document>("activityResources")
        .find(doc! {"status":{"$ne":"D"},"$or":refs})
        .await?;
    let mut scopes = vec![];
    while let Some(mut row) = records.try_next().await? {
        if !referenced_asset_ids(&row).iter().any(|key| key == id) {
            continue;
        }
        filter_resource_assets(&mut row, |key| key != id);
        let (assets, excluded) = resource_details(db, referenced_asset_ids(&row)).await?;
        let metrics = resource_metrics(&row, &assets, &excluded);
        write_resource_snapshot(db, &mut row, metrics, actor, now, true, false).await?;
        let scope = (
            text(&row, "ownerId").to_string(),
            text(&row, "subEventId").to_string(),
        );
        if !scope.0.is_empty() && !scope.1.is_empty() && !scopes.contains(&scope) {
            scopes.push(scope)
        }
    }
    refresh_resource_projections(db, &scopes).await
}

// Transfer only the assignment whose current manager matches the departure.
pub async fn transfer_scoped_asset_manager(
    db: &Database,
    event: &str,
    sub: &str,
    id: &str,
    from: &str,
    to: &str,
) -> Result<bool> {
    if from.is_empty()
        || to.is_empty()
        || from == to
        || id.is_empty()
        || id.contains(['.', '\0'])
        || id.starts_with('$')
    {
        return Ok(false);
    }
    for kind in TYPES {
        let path = format!("assetSettingsByType.{kind}.{id}.addedByUserId");
        let mut filter = resource_scope(event, sub);
        filter.insert(&path, from);
        let result=db.collection::<Document>("activityResources").update_one(filter,doc!{"$set":{path:to,"updatedDate":iso(OffsetDateTime::now_utc()),"updatedUser":to}}).await?;
        if result.modified_count == 1 {
            super::activities_members::refresh_event_members(db, event, true).await?;
            return Ok(true);
        }
    }
    Ok(false)
}
