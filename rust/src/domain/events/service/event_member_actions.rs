use super::{
    activities_members::{event_managers, refresh_event_members, resource, role_of, status, text},
    event_member_invites::event_join_lock,
    event_participation_ticket::reconcile_participation,
    event_ticket::ticket_admin,
};
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
};
use myscoutee_base::common::{distinct_ids, iso};
use time::OffsetDateTime;
const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;

#[derive(Default)]
pub struct EventActionResult {
    pub changed: bool,
    pub telemetry: Option<&'static str>,
}

pub async fn apply_event_role(
    db: &Database,
    id: &str,
    actor: &str,
    target: &str,
    action: &str,
) -> Result<EventActionResult, StatusCode> {
    if id.is_empty() || actor.is_empty() || target.is_empty() {
        return Ok(EventActionResult::default());
    }
    let _guard = event_join_lock(id).lock().await;
    let event = resource(db, "event", id).await.map_err(|_| STORAGE)?;
    if event.is_empty() {
        return Err(StatusCode::FORBIDDEN);
    }
    let members = db.collection::<Document>("activityMembers");
    let rows: Vec<Document> = members
        .find(doc! {"ownerType":"event","ownerId":id,"userId":{"$in":[actor,target]}})
        .projection(doc! {"userId":1,"role":1,"status":1,"ownerType":1})
        .await
        .map_err(|_| STORAGE)?
        .try_collect()
        .await
        .map_err(|_| STORAGE)?;
    let own = rows.iter().find(|m| text(m, "userId") == actor);
    let current = rows.iter().find(|m| text(m, "userId") == target);
    let managers = event_managers(db, "event", id, &rows)
        .await
        .map_err(|_| STORAGE)?;
    let admin = ticket_admin(&event, actor)
        || own.is_some_and(|m| status(m) == "accepted" && role_of(m, &event, &managers) == "Admin");
    let manage =
        admin || own.is_some_and(|m| status(m) == "accepted" && text(m, "role") == "Manager");
    let accepted = current.is_some_and(|m| status(m) == "accepted");
    let now = iso(OffsetDateTime::now_utc());
    let mut patch = doc! {"actionAtIso":&now,"updatedDate":&now,"updatedUser":actor};
    let action = action.trim().to_ascii_lowercase();
    let telemetry = match action.as_str() {
        "set-organizer-only" | "set-participant" => {
            if actor != target || !manage {
                return Err(StatusCode::FORBIDDEN);
            }
            if !accepted && !current.is_some_and(|m| status(m) == "pending") {
                return Ok(EventActionResult::default());
            }
            patch.insert("organizerOnly", action == "set-organizer-only");
            None
        }
        "promote-admin" => {
            if actor == target
                || !admin
                || !accepted
                || current.is_some_and(|m| role_of(m, &event, &managers) == "Admin")
            {
                return Err(StatusCode::FORBIDDEN);
            }
            patch.insert("role", "Admin");
            Some("event.member.admin-promoted")
        }
        "step-down-admin" => {
            if actor != target
                || actor == text(&event, "creatorUserId")
                || !accepted
                || !current.is_some_and(|m| role_of(m, &event, &managers) == "Admin")
            {
                return Err(StatusCode::FORBIDDEN);
            }
            patch.insert("role", "Member");
            Some("event.member.admin-stepped-down")
        }
        _ => return Err(StatusCode::BAD_REQUEST),
    };
    let current = current.ok_or(StatusCode::FORBIDDEN)?;
    if telemetry.is_some() {
        patch.extend(doc!{"status":"accepted","pendingSource":null,"requestKind":null,"invitedByUserId":null});
    }
    let filter =
        doc! {"_id":current.get("_id"),"status":current.get("status"),"role":current.get("role")};
    let update = members
        .update_one(filter, doc! {"$set":patch})
        .await
        .map_err(|_| STORAGE)?;
    if update.matched_count == 0 {
        return Ok(EventActionResult::default());
    }
    if telemetry.is_some() {
        reconcile_participation(db, id, None)
            .await
            .map_err(|_| STORAGE)?;
    }
    refresh_event_members(db, id, true)
        .await
        .map_err(|_| STORAGE)?;
    Ok(EventActionResult {
        changed: true,
        telemetry,
    })
}

// Check the latest basket under the same lock as acceptance and invitations.
pub async fn expire_pending_checkout(
    db: &Database,
    id: &str,
    uid: &str,
    now: &str,
    keep: impl Future<Output = mongodb::error::Result<bool>>,
) -> mongodb::error::Result<bool> {
    let _guard = event_join_lock(id).lock().await;
    if keep.await? {
        return Ok(false);
    }
    expire_pending_locked(db, id, uid, now).await
}
pub fn deleted_member_fields(actor: &str, now: &str) -> Document {
    doc! {"status":"deleted","statusBeforeSuppression":null,"suppressionRootOwnerId":null,"suppressedAtIso":null,"pendingSource":null,"requestKind":null,"actionAtIso":now,"updatedDate":now,"updatedUser":actor}
}

async fn expire_pending_locked(
    db: &Database,
    id: &str,
    uid: &str,
    now: &str,
) -> mongodb::error::Result<bool> {
    use super::activities_members::invitation;
    let members = db.collection::<Document>("activityMembers");
    let mut filter = doc! {"ownerType":"event","ownerId":id,"userId":uid};
    let Some(current) = members.find_one(filter.clone()).await? else {
        return Ok(false);
    };
    if current.get_str("status") != Ok("pending") || invitation(&current) {
        return Ok(false);
    }
    for key in [
        "_id",
        "status",
        "pendingSource",
        "requestKind",
        "actionAtIso",
    ] {
        filter.insert(key, current.get(key));
    }
    let patch = deleted_member_fields("checkout-basket-purge", now);
    let result = members.update_one(filter, doc! {"$set":patch}).await?;
    if result.modified_count == 0 {
        return Ok(false);
    }
    refresh_event_members(db, id, true).await?;
    Ok(true)
}

#[derive(Default)]
pub struct EventApproval {
    pub event: Document,
    pub at: String,
    pub expired: bool,
    pub awaiting_payment: bool,
    pub invitation: bool,
    pub accepted: Vec<String>,
    pub recipients: Vec<String>,
    pub member_name: String,
}

pub async fn approve_event_member(
    db: &Database,
    user: &Document,
    id: &str,
    target: &str,
) -> Result<Option<EventApproval>, StatusCode> {
    use super::{
        activities_members::{invitation, member_event},
        event_join::tournament_admission_locked,
        event_member_invites::occupies_capacity,
    };
    use crate::domain::{
        access::security::member_policy_facts::can_apply_event_member_action,
        payments::service::event_checkout_basket::{approval_payment, finalize_reservation},
    };
    use myscoutee_base::domain::accounts::count;
    let actor = text(user, "userId");
    if actor.is_empty() || id.is_empty() || target.is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let _guard = event_join_lock(id).lock().await;
    let event = member_event(db, id, true).await.map_err(|_| STORAGE)?;
    if event.is_empty() || text(&event, "workspaceGroupId") != text(user, "workspaceGroupId") {
        return Err(StatusCode::FORBIDDEN);
    }
    let members = db.collection::<Document>("activityMembers");
    let mut filter = doc! {"ownerType":"event","ownerId":id};
    let mut rows:Vec<Document>=members.find(filter.clone()).projection(doc!{"ownerType":1,"userId":1,"role":1,"requestKind":1,"status":1,"pendingSource":1,"actionAtIso":1,"organizerOnly":1}).await.map_err(|_|STORAGE)?.try_collect().await.map_err(|_|STORAGE)?;
    let pos = rows
        .iter()
        .position(|row| text(row, "userId") == target)
        .ok_or(StatusCode::FORBIDDEN)?;
    let current = &rows[pos];
    if !can_apply_event_member_action(db, "event.member.accept", &event, actor, target, current)
        .await
        .map_err(|_| STORAGE)?
    {
        return Err(StatusCode::FORBIDDEN);
    }
    if status(current) != "pending"
        || invitation(current)
        || text(current, "requestKind") == "payment"
    {
        return Ok(None);
    }
    if tournament_admission_locked(&event) {
        return Err(StatusCode::CONFLICT);
    }
    let now = iso(OffsetDateTime::now_utc());
    let (expired, waiting) = approval_payment(db, target, id, text(current, "actionAtIso"), &now)
        .await
        .map_err(|_| STORAGE)?;
    if expired {
        if keep_basket(db, id, target, &now)
            .await
            .map_err(|_| STORAGE)?
        {
            return Ok(None);
        }
        let changed = expire_pending_locked(db, id, target, &now)
            .await
            .map_err(|_| STORAGE)?;
        return Ok(changed.then(|| EventApproval {
            expired: true,
            ..Default::default()
        }));
    }
    let capacity = count(&event, "capacityTotal");
    if !waiting && capacity > 0 {
        let occupied = distinct_ids(
            rows.iter()
                .filter(|row| occupies_capacity(row))
                .map(|row| text(row, "userId"))
                .filter(|u| *u != target),
        );
        if occupied.len() as i64 >= capacity {
            return Ok(None);
        }
    }
    let mut patch = doc! {"status":"accepted","pendingSource":null,"requestKind":null,"invitedByUserId":null,"actionAtIso":&now,"updatedDate":&now,"updatedUser":actor};
    if waiting {
        patch.extend(doc! {"status":"pending","pendingSource":"member","requestKind":"payment"})
    }
    for key in [
        "_id",
        "status",
        "pendingSource",
        "requestKind",
        "actionAtIso",
    ] {
        filter.insert(key, current.get(key));
    }
    let result = members
        .update_one(filter, doc! {"$set":patch})
        .await
        .map_err(|_| STORAGE)?;
    if result.matched_count == 0 {
        return Ok(None);
    }
    finalize_reservation(db, target, id, waiting)
        .await
        .map_err(|_| STORAGE)?;
    reconcile_participation(db, id, None)
        .await
        .map_err(|_| STORAGE)?;
    refresh_event_members(db, id, true)
        .await
        .map_err(|_| STORAGE)?;
    let mut approval = EventApproval {
        event,
        at: now,
        awaiting_payment: waiting,
        ..Default::default()
    };
    if waiting {
        return Ok(Some(approval));
    }
    rows[pos].insert("status", "accepted");
    joined_audience(db, &mut approval, &rows, target, false).await?;
    Ok(Some(approval))
}

pub(super) async fn joined_audience(
    db: &Database,
    approval: &mut EventApproval,
    rows: &[Document],
    target: &str,
    invited: bool,
) -> Result<(), StatusCode> {
    use super::activities_members::load_event_managers;
    use myscoutee_base::domain::accounts::profile_strings;
    approval.invitation = invited;
    let id = text(&approval.event, "sourceId");
    approval.member_name = member_display_name(db, target).await?;
    let managers = load_event_managers(db, id).await.map_err(|_| STORAGE)?;
    let event = &approval.event;
    let mut recipients = vec![text(event, "creatorUserId").to_owned()];
    recipients.extend(profile_strings(event, "admins"));
    let blind = text(event, "blindMode").eq_ignore_ascii_case("Blind Event");
    let accepted: Vec<_> = rows
        .iter()
        .filter(|row| status(row) == "accepted")
        .collect();
    approval.accepted = distinct_ids(accepted.iter().map(|row| text(row, "userId")));
    if invited || text(event, "parentEventId").is_empty() {
        for row in rows {
            if status(row) != "accepted"
                && (!invited || matches!(status(row), "deleted" | "suppressed" | "removed"))
            {
                continue;
            }
            if !blind || matches!(role_of(row, event, &managers), "Admin" | "Manager") {
                recipients.push(text(row, "userId").to_owned())
            }
        }
        approval.recipients = distinct_ids(
            recipients
                .iter()
                .map(String::as_str)
                .filter(|u| *u != target),
        );
    }
    Ok(())
}

pub(super) async fn member_display_name(db: &Database, target: &str) -> Result<String, StatusCode> {
    let row = db
        .collection::<Document>("users")
        .find_one(doc! {"userId":target})
        .projection(doc! {"name":1})
        .await
        .map_err(|_| STORAGE)?
        .unwrap_or_default();
    Ok(match text(&row, "name") {
        "" => target,
        n => n,
    }
    .to_owned())
}

#[derive(Default)]
pub struct EventMemberStatus {
    pub event: Document,
    pub rooms: Vec<String>,
    pub accepted: Vec<String>,
    pub name: String,
    pub at: String,
    pub action: &'static str,
    pub description: &'static str,
}

pub(super) async fn tournament_rooms(db: &Database, id: &str) -> Result<Vec<String>, StatusCode> {
    let ids=db.collection::<Document>("events").distinct("sourceId",doc!{"parentEventId":id,"generated":true,"eventType":{"$regex":"^tournament-room$","$options":"i"}}).await.map_err(|_|STORAGE)?;
    Ok(distinct_ids(ids.iter().filter_map(|s| s.as_str())))
}

pub async fn change_event_member_status(
    db: &Database,
    user: &Document,
    id: &str,
    target: &str,
    action: &str,
) -> Result<Option<EventMemberStatus>, StatusCode> {
    use super::activities_members::{member_event, member_snapshot, save_event_members};
    use crate::domain::{
        access::security::member_policy_facts::can_apply_event_member_action,
        payments::service::event_checkout_basket::finalize_reservation,
    };
    let actor = text(user, "userId");
    if actor.is_empty() || id.is_empty() || target.is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let (before, after, label, description) = match action {
        "disqualify" => (
            "accepted",
            "disqualified",
            "disqualified",
            "disqualified from",
        ),
        "reinstate" => ("disqualified", "accepted", "reinstated", "reinstated to"),
        _ => return Err(StatusCode::BAD_REQUEST),
    };
    let _guard = event_join_lock(id).lock().await;
    let event = member_event(db, id, true).await.map_err(|_| STORAGE)?;
    if event.is_empty() || text(&event, "workspaceGroupId") != text(user, "workspaceGroupId") {
        return Err(StatusCode::FORBIDDEN);
    }
    let members = db.collection::<Document>("activityMembers");
    let mut filter = doc! {"ownerType":"event","ownerId":id,"userId":target};
    let current = members
        .find_one(filter.clone())
        .await
        .map_err(|_| STORAGE)?
        .unwrap_or_default();
    if !can_apply_event_member_action(
        db,
        &format!("event.member.{action}"),
        &event,
        actor,
        target,
        &current,
    )
    .await
    .map_err(|_| STORAGE)?
    {
        return Err(StatusCode::FORBIDDEN);
    }
    if current.is_empty() || status(&current) != before {
        return Ok(None);
    }
    let name = member_display_name(db, target).await?;
    let at = iso(OffsetDateTime::now_utc());
    let patch = doc! {"$set":{"status":after,"pendingSource":null,"requestKind":null,"invitedByUserId":null,"actionAtIso":&at,"updatedDate":&at,"updatedUser":actor}};
    filter.insert("_id", current.get("_id"));
    filter.insert("status", current.get("status"));
    if members
        .update_one(filter, patch.clone())
        .await
        .map_err(|_| STORAGE)?
        .matched_count
        == 0
    {
        return Err(StatusCode::CONFLICT);
    }
    let ids = tournament_rooms(db, id).await?;
    let mut rooms = Vec::new();
    if !ids.is_empty() {
        let filter =
            doc! {"ownerType":"event","ownerId":{"$in":ids},"userId":target,"status":before};
        let affected = members
            .distinct("ownerId", filter.clone())
            .await
            .map_err(|_| STORAGE)?;
        rooms = distinct_ids(affected.iter().filter_map(|v| v.as_str()));
        if !rooms.is_empty() {
            members
                .update_many(filter, patch)
                .await
                .map_err(|_| STORAGE)?;
            for room in &rooms {
                refresh_event_members(db, room, false)
                    .await
                    .map_err(|_| STORAGE)?;
            }
        }
    }
    if after == "accepted" {
        finalize_reservation(db, target, id, false)
            .await
            .map_err(|_| STORAGE)?;
    }
    reconcile_participation(db, id, None)
        .await
        .map_err(|_| STORAGE)?;
    let patch = member_snapshot(db, "event", id, true)
        .await
        .map_err(|_| STORAGE)?;
    let accepted =
        myscoutee_base::domain::accounts::profile_strings(&patch, "acceptedMemberUserIds");
    save_event_members(db, id, true, patch)
        .await
        .map_err(|_| STORAGE)?;
    Ok(Some(EventMemberStatus {
        event,
        rooms,
        accepted,
        name,
        at,
        action: label,
        description,
    }))
}

pub async fn keep_basket(
    db: &Database,
    id: &str,
    uid: &str,
    now: &str,
) -> mongodb::error::Result<bool> {
    use crate::domain::payments::service::event_checkout_basket::load_basket;
    Ok(load_basket(db, uid, id).await?.is_some_and(|basket| {
        basket
            .items
            .iter()
            .any(|i| i.status == "pay" || i.expires_at_iso.as_str() > now)
    }))
}
