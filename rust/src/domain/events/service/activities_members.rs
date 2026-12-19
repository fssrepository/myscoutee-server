use crate::domain::events::dto::activity_members_dtos::{KnownMember, MemberOwner};
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
    error::Result,
};
use myscoutee_base::{
    common::{distinct_ids, sortable_date},
    domain::accounts::count,
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

pub(super) fn text<'a>(d: &'a Document, key: &str) -> &'a str {
    d.get_str(key).unwrap_or_default().trim()
}
pub(super) fn status(d: &Document) -> &str {
    match text(d, "status") {
        s @ ("I" | "pending" | "deleted" | "removed" | "suppressed" | "disqualified") => s,
        _ => "accepted",
    }
}

pub(super) fn member_id(m: &Document) -> String {
    m.get_object_id("_id")
        .map(|oid| oid.to_hex())
        .unwrap_or_else(|_| text(m, "_id").to_owned())
}
pub(super) async fn resource(db: &Database, kind: &str, id: &str) -> Result<Document> {
    match kind {
        "asset" => Ok(db
            .collection::<Document>("assets")
            .find_one(doc! {"assetId":id})
            .projection(doc! {"ownerUserId":1,"capacityTotal":1})
            .await?
            .unwrap_or_default()),
        "event" => member_event(db, id, false).await,
        _ => Ok(Document::new()),
    }
}

pub(super) fn priority(m: &Document, source: &Document, managers: &HashSet<String>) -> i32 {
    if status(m) == "pending" {
        return 0;
    }
    if role_of(m, source, managers) != "Member" {
        return 1;
    }
    2
}

pub async fn summary(db: &Database, user: &Document, owner: &MemberOwner) -> Result<Option<Value>> {
    let (kind, id) = (owner.kind.trim(), owner.id.trim());
    if id.is_empty() || !matches!(kind, "event" | "subEvent" | "group" | "asset") {
        return Ok(None);
    }
    if kind == "event" && !member_access(db, user, id, "", "", false).await? {
        return Ok(None);
    }
    let result = member_snapshot(db, kind, id, false).await?;
    Ok(Some(json!(result)))
}

pub(super) fn invitation(m: &Document) -> bool {
    text(m, "pendingSource") == "admin"
        || matches!(text(m, "requestKind"), "invite" | "waitlist-invite")
}

pub(super) fn ordered_accepted_ids(
    rows: &mut [Document],
    source: &Document,
    managers: &HashSet<String>,
) -> Vec<String> {
    rows.sort_by(|a, b| {
        priority(a, source, managers)
            .cmp(&priority(b, source, managers))
            .then_with(|| {
                sortable_date(text(b, "actionAtIso")).cmp(&sortable_date(text(a, "actionAtIso")))
            })
            .then_with(|| text(a, "userId").cmp(text(b, "userId")))
    });
    distinct_ids(
        rows.iter()
            .filter(|m| status(m) == "accepted" && m.get_bool("organizerOnly") != Ok(true))
            .map(|m| text(m, "userId")),
    )
}

pub(super) async fn member_snapshot(
    db: &Database,
    kind: &str,
    id: &str,
    patch: bool,
) -> Result<Document> {
    let source = resource(db, kind, id).await?;
    let mut rows: Vec<Document> = db
        .collection::<Document>("activityMembers")
        .find(doc! {"ownerType":kind,"ownerId":id})
        .projection(
            doc! {"ownerType":1,"userId":1,"status":1,"role":1,"actionAtIso":1,"organizerOnly":1,"pendingSource":1,"requestKind":1},
        )
        .await?
        .try_collect()
        .await?;
    let managers = event_managers(db, kind, id, &rows).await?;
    Ok(roster_snapshot(
        kind, id, &source, &mut rows, &managers, patch,
    ))
}
pub(super) fn roster_snapshot(
    kind: &str,
    id: &str,
    source: &Document,
    rows: &mut [Document],
    managers: &HashSet<String>,
    patch: bool,
) -> Document {
    let accepted = ordered_accepted_ids(rows, source, managers);
    let pending = distinct_ids(
        rows.iter()
            .filter(|m| status(m) == "pending")
            .map(|m| text(m, "userId")),
    );
    let n = accepted.len() as i32;
    let capacity = count(source, "capacityTotal").max(i64::from(n)) as i32;
    let mut result = doc! {"acceptedMembers":n,"pendingMembers":pending.len() as i32,"capacityTotal":capacity,"acceptedMemberUserIds":accepted,"pendingMemberUserIds":pending};
    if !patch {
        result.insert("ownerType", kind);
        result.insert("ownerId", id);
        return result;
    }
    let select = |pick: fn(&Document) -> bool| {
        distinct_ids(rows.iter().filter(|m| pick(m)).map(|m| text(m, "userId")))
    };
    let admins = distinct_ids(
        rows.iter()
            .filter(|m| status(m) == "accepted" && role_of(m, source, managers) == "Admin")
            .map(|m| text(m, "userId")),
    );
    result.insert("admins", admins);
    result.insert(
        "invitedMemberUserIds",
        select(|m| status(m) == "I" || status(m) == "pending" && invitation(m)),
    );
    result.insert(
        "pendingRequestMemberUserIds",
        select(|m| status(m) == "pending" && !invitation(m)),
    );
    result.insert("full", capacity > 0 && n >= capacity);
    result
}

pub fn sync_roster(rows: Vec<Value>, known: &[KnownMember]) -> Value {
    let revisions = known
        .iter()
        .map(|k| (k.id.as_str(), k.revision.as_deref().unwrap_or_default()))
        .collect::<HashMap<_, _>>();
    let current = rows
        .iter()
        .filter_map(|row| row["id"].as_str())
        .collect::<HashSet<_>>();
    let removed = known
        .iter()
        .filter(|k| !current.contains(k.id.as_str()))
        .map(|k| &k.id)
        .collect::<Vec<_>>();
    let total = rows.len();
    let upserts = rows
        .into_iter()
        .filter(|row| {
            let id = row["id"].as_str().unwrap_or_default();
            !revisions.contains_key(id) || row["revision"].as_str() != revisions.get(id).copied()
        })
        .collect::<Vec<_>>();
    json!({"upserts":upserts,"removedIds":removed,"total":total})
}

// Older memberships may not have a role. Resolve asset managers once per event.
pub(super) async fn event_managers(
    db: &Database,
    kind: &str,
    id: &str,
    rows: &[Document],
) -> Result<HashSet<String>> {
    if kind != "event"
        || rows
            .iter()
            .all(|m| matches!(text(m, "role"), "Admin" | "Manager" | "Member"))
    {
        return Ok(HashSet::new());
    }
    load_event_managers(db, id).await
}
pub(super) async fn load_event_managers(db: &Database, id: &str) -> Result<HashSet<String>> {
    Ok(managers_by_event(db, vec![id.to_owned()])
        .await?
        .remove(id)
        .unwrap_or_default())
}
pub(super) async fn managers_by_event(
    db: &Database,
    ids: Vec<String>,
) -> Result<HashMap<String, HashSet<String>>> {
    use mongodb::bson::Bson;
    let mut groups = HashMap::<String, HashSet<String>>::new();
    if ids.is_empty() {
        return Ok(groups);
    }
    let mut resources=db.collection::<Document>("activityResources").find(doc!{"ownerId":{"$in":ids},"status":{"$ne":"D"}}).projection(doc!{"ownerId":1,"assetAssignmentIds":1,"assetSettingsByType":1,"supplyContributionEntriesByAssetId":1,"assetOwnerUserId":1}).await?;
    while let Some(r) = resources.try_next().await? {
        let managers = groups.entry(text(&r, "ownerId").into()).or_default();
        let mut managed = r.get_document("assetAssignmentIds").is_ok_and(|a| {
            a.values()
                .filter_map(Bson::as_array)
                .flatten()
                .filter_map(Bson::as_str)
                .any(|s| !s.trim().is_empty())
        }) || r
            .get_document("supplyContributionEntriesByAssetId")
            .is_ok_and(|a| {
                a.iter().any(|(key, v)| {
                    !key.trim().is_empty() && v.as_array().is_some_and(|items| !items.is_empty())
                })
            });
        if let Ok(settings) = r.get_document("assetSettingsByType") {
            for group in settings.values().filter_map(Bson::as_document) {
                managed |= group.keys().any(|k| !k.trim().is_empty());
                for entry in group.values().filter_map(Bson::as_document) {
                    let uid = text(entry, "addedByUserId");
                    if !uid.is_empty() {
                        managers.insert(uid.to_owned());
                    }
                }
            }
        }
        let uid = text(&r, "assetOwnerUserId");
        if managed && !uid.is_empty() {
            managers.insert(uid.to_owned());
        }
    }
    Ok(groups)
}
pub(super) fn role_of<'a>(
    m: &'a Document,
    source: &Document,
    managers: &HashSet<String>,
) -> &'a str {
    let role = text(m, "role");
    if matches!(role, "Admin" | "Manager" | "Member") {
        return role;
    }
    let uid = text(m, "userId");
    match text(m, "ownerType") {
        "event"
            if text(source, "creatorUserId") == uid
                || source.get_array("admins").is_ok_and(|a| {
                    a.iter()
                        .any(|id| id.as_str().is_some_and(|s| s.trim() == uid))
                }) =>
        {
            "Admin"
        }
        "asset" if text(source, "ownerUserId") == uid => "Manager",
        "event" if managers.contains(uid) => "Manager",
        _ => "Member",
    }
}

pub(super) async fn refresh_event_members(
    db: &Database,
    id: &str,
    refresh_slots: bool,
) -> Result<()> {
    let patch = member_snapshot(db, "event", id, true).await?;
    save_event_members(db, id, refresh_slots, patch).await
}
pub(super) async fn save_event_members(
    db: &Database,
    id: &str,
    refresh_slots: bool,
    patch: Document,
) -> Result<()> {
    db.collection::<Document>("events")
        .update_many(doc! {"sourceId":id}, doc! {"$set":patch})
        .await?;
    if refresh_slots {
        super::event_slot_read_model::refresh_event_slots(db, id).await?;
    }
    Ok(())
}

pub(super) async fn member_event(db: &Database, id: &str, admission: bool) -> Result<Document> {
    let mut projection = doc! {"status":1,"eventType":1,"updatedDate":1,"creatorUserId":1,"admins":1,"capacityTotal":1};
    if admission {
        for key in [
            "sourceId",
            "workspaceGroupId",
            "parentEventId",
            "pricing",
            "location",
            "cancelledAtIso",
            "title",
            "avatar",
            "imageUrl",
            "blindMode",
            "startAtIso",
            "endAtIso",
            "subEvents",
        ] {
            projection.insert(key, 1);
        }
    }
    let mut events = db
        .collection::<Document>("events")
        .find(doc! {"sourceId":id})
        .projection(projection)
        .await?;
    let mut preferred = Document::new();
    while let Some(row) = events.try_next().await? {
        if preferred.is_empty() || event_rank(&row) >= event_rank(&preferred) {
            preferred = row
        }
    }
    Ok(preferred)
}

pub(super) fn event_rank(e: &Document) -> (bool, i64) {
    (
        text(e, "status") == "A",
        sortable_date(text(e, "updatedDate")),
    )
}

impl super::event_cancellation::EventAction {
    // Repair only the creator's membership, retaining existing history.
    pub async fn ensure_creator_admin(
        &self,
        db: &Database,
    ) -> std::result::Result<bool, axum::http::StatusCode> {
        use super::{
            event_member_invites::event_join_lock,
            event_participation_ticket::reconcile_participation,
        };
        use crate::domain::{
            accounts::service::user_activity_counters::refresh_event_source_counters,
            affinity::service::affinity_recompute_task::event_members_changed,
            payments::service::event_checkout_basket::finalize_reservation,
        };
        use axum::http::StatusCode;
        use myscoutee_base::common::{first_non_blank, iso};
        let storage = |_| StatusCode::SERVICE_UNAVAILABLE;
        let uid = text(&self.event, "creatorUserId");
        if uid.is_empty() {
            return Ok(false);
        }
        let _guard = event_join_lock(&self.id).lock().await;
        let members = db.collection::<Document>("activityMembers");
        let filter = doc! {"ownerType":"event","ownerId":&self.id,"userId":uid};
        if members
            .find_one(filter.clone())
            .await
            .map_err(storage)?
            .is_some_and(|m| {
                status(&m) == "accepted"
                    && text(&m, "role") == "Admin"
                    && ["pendingSource", "requestKind", "invitedByUserId"]
                        .iter()
                        .all(|key| text(&m, key).is_empty())
            })
        {
            return Ok(false);
        }
        let now = iso(time::OffsetDateTime::now_utc());
        let start = first_non_blank([text(&self.event, "startAtIso"), &now]).unwrap_or(&now);
        let actor = first_non_blank([self.actor.as_str(), uid]).unwrap_or(uid);
        let created = doc! {"syncKey":uuid::Uuid::new_v4().to_string(),"actionAtIso":start,"metAtIso":start,"metWhere":text(&self.event,"location"),"createdDate":&now,"createdUser":uid};
        let fields = doc! {"status":"accepted","role":"Admin","pendingSource":null,"requestKind":null,"invitedByUserId":null,"managerGrantedByUserId":null,"updatedDate":&now,"updatedUser":actor};
        members
            .update_one(filter, doc! {"$set":fields,"$setOnInsert":created})
            .upsert(true)
            .await
            .map_err(storage)?;
        event_members_changed(db, &self.id, actor)
            .await
            .map_err(storage)?;
        finalize_reservation(db, uid, &self.id, false)
            .await
            .map_err(storage)?;
        reconcile_participation(db, &self.id, None)
            .await
            .map_err(storage)?;
        refresh_event_members(db, &self.id, true)
            .await
            .map_err(storage)?;
        refresh_event_source_counters(db, &self.id).await?;
        Ok(true)
    }
}

use crate::domain::access::security::member_policy_facts::event_member_allowed;
pub(super) async fn member_access(
    db: &Database,
    user: &Document,
    id: &str,
    event: &str,
    stage: &str,
    sync: bool,
) -> mongodb::error::Result<bool> {
    let allowed = event_member_allowed(db, "event.member.view", id, user).await?;
    if allowed
        || sync
        || event.is_empty()
        || stage.is_empty()
        || !id.starts_with(&format!("random-room:{event}:{stage}:"))
    {
        return Ok(allowed);
    }
    let room = resource(db, "event", id).await?;
    if !matches!(text(&room, "eventType"), "random-room" | "tournament-room") {
        return Ok(false);
    }
    event_member_allowed(db, "event.member.view", event, user).await
}

pub(super) async fn sync_accepted_owner_members(
    db: &Database,
    kind: &str,
    id: &str,
    actor: &str,
    ids: &[String],
    current: &[Document],
    now: &str,
) -> std::result::Result<(), axum::http::StatusCode> {
    use super::event_member_actions::deleted_member_fields;
    use axum::http::StatusCode;
    use myscoutee_base::common::first_non_blank;
    const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;
    let existing: HashMap<_, _> = current.iter().map(|m| (text(m, "userId"), m)).collect();
    let retained: HashSet<_> = ids.iter().map(String::as_str).collect();
    if ids.iter().any(|uid| {
        existing
            .get(uid.as_str())
            .is_some_and(|m| status(m) == "suppressed")
    }) {
        return Err(StatusCode::CONFLICT);
    }
    let managers = if kind == "event" {
        load_event_managers(db, id).await.map_err(|_| STORAGE)?
    } else {
        HashSet::new()
    };
    let empty = Document::new();
    for uid in distinct_ids(ids.iter().map(String::as_str)) {
        let row = existing.get(uid.as_str()).copied().unwrap_or(&empty);
        let role = match text(row, "role") {
            s @ ("Admin" | "Manager") => s,
            _ if managers.contains(&uid) => "Manager",
            _ => "Member",
        };
        let created = if row.is_empty() {
            first_non_blank([actor, &uid]).unwrap_or_default()
        } else {
            text(row, "createdUser")
        };
        let mut patch = doc! {"ownerType":kind,"ownerId":id,"userId":&uid,"role":role,"status":"accepted","pendingSource":null,"requestKind":null,"invitedByUserId":null,"actionAtIso":now,"metAtIso":first_non_blank([text(row,"metAtIso"),now]),"metWhere":text(row,"metWhere"),"createdDate":first_non_blank([text(row,"createdDate"),now]),"createdUser":created,"updatedDate":now,"updatedUser":first_non_blank([actor,text(row,"updatedUser"),&uid])};
        if text(row, "syncKey").is_empty() {
            patch.insert("syncKey", uuid::Uuid::new_v4().to_string());
        }
        save_member(db, row, patch).await?;
    }
    for row in current {
        let uid = text(row, "userId");
        if uid.is_empty()
            || retained.contains(uid)
            || matches!(status(row), "removed" | "deleted" | "suppressed")
        {
            continue;
        }
        save_member(db, row, deleted_member_fields(actor, now)).await?;
    }
    Ok(())
}

pub(super) async fn save_member(
    db: &Database,
    row: &Document,
    patch: Document,
) -> std::result::Result<(), axum::http::StatusCode> {
    use axum::http::StatusCode;
    const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;
    let collection = db.collection::<Document>("activityMembers");

    if row.is_empty() {
        if let Err(e) = collection.insert_one(patch).await {
            return Err(
                if matches!(e.kind.as_ref(),mongodb::error::ErrorKind::Write(mongodb::error::WriteFailure::WriteError(w)) if w.code==11000)
                {
                    StatusCode::CONFLICT
                } else {
                    STORAGE
                },
            );
        }
    } else {
        let result=collection.update_one(doc!{"_id":row.get("_id"),"status":row.get("status"),"updatedDate":row.get("updatedDate")},doc!{"$set":patch}).await.map_err(|_|STORAGE)?;
        if result.matched_count == 0 {
            return Err(StatusCode::CONFLICT);
        }
    }
    Ok(())
}

pub async fn notification_audience(
    db: &Database,
    event_id: &str,
    scope: &str,
) -> Result<Vec<String>> {
    let snapshot = member_snapshot(db, "event", event_id, scope == "all").await?;
    let fields: &[&str] = match scope {
        "accepted" => &["acceptedMemberUserIds"],
        "pending" => &["pendingMemberUserIds"],
        "all" => &[
            "acceptedMemberUserIds",
            "pendingMemberUserIds",
            "invitedMemberUserIds",
            "pendingRequestMemberUserIds",
        ],
        _ => &["acceptedMemberUserIds", "pendingMemberUserIds"],
    };
    Ok(distinct_ids(
        fields
            .iter()
            .flat_map(|key| snapshot.get_array(*key).into_iter().flatten())
            .filter_map(|v| v.as_str()),
    ))
}
