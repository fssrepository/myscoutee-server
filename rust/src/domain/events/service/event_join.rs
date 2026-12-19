use super::{
    activities_events::preferred_record,
    activities_members::{
        invitation, load_event_managers, refresh_event_members, role_of, status, text,
    },
    event_invite_notification::notify_join_request_changed,
    event_member_actions::{EventApproval, joined_audience},
    event_member_invites::{event_join_lock, occupies_capacity},
    event_ownership::stored_status,
    event_vip_invitation::{accept, issue},
};
use crate::domain::access::security::member_policy_facts::event_member_allowed;
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc, oid::ObjectId},
    error::{ErrorKind, WriteFailure},
};
use myscoutee_base::{
    common::{distinct_ids, first_non_blank, iso, parse_instant},
    domain::{
        accounts::{count, profile_strings},
        notifications::{NotificationDelivery, service::user_notification::Inbox},
    },
};
use time::OffsetDateTime;
use uuid::Uuid;
const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;

pub(super) fn tournament_admission_locked(event: &Document) -> bool {
    event
        .get_array("subEvents")
        .into_iter()
        .flatten()
        .filter_map(Bson::as_document)
        .find(|s| crate::domain::events::document::activity_event::is_tournament_stage(s))
        .is_some_and(|s| {
            matches!(
                text(s, "stageStatus").to_ascii_uppercase().as_str(),
                "A" | "SR" | "F" | "S"
            )
        })
}

pub fn record_full(event: &Document) -> bool {
    use super::event_slot_read_model::{slot_parent, slot_parent_full};
    if slot_parent(event) {
        return slot_parent_full(
            event
                .get_array("upcomingSlots")
                .map(Vec::as_slice)
                .unwrap_or_default(),
        );
    }

    let total = count(event, "capacityTotal");
    let accepted = distinct_ids(
        profile_strings(event, "acceptedMemberUserIds")
            .iter()
            .map(String::as_str),
    );
    event.get_bool("full") == Ok(true)
        || total > 0 && count(event, "acceptedMembers").max(accepted.len() as i64) >= total
}

async fn payment_pending(db: &Database, id: &str, uid: &str) -> Result<bool, StatusCode> {
    use crate::domain::payments::repository::event_checkout_basket_items::{
        DISPLAY, ITEMS, basket_filter, basket_order,
    };
    let mut filter = basket_filter(id, &DISPLAY);
    filter.insert("userId", uid);
    filter.insert("expiresAtIso", doc! {"$type":"string","$ne":""});
    let basket = db
        .collection::<Document>(ITEMS)
        .find_one(filter)
        .projection(doc! {"expiresAtIso":1})
        .sort(basket_order())
        .await
        .map_err(|_| STORAGE)?;
    Ok(basket
        .and_then(|row| parse_instant(text(&row, "expiresAtIso")))
        .is_some_and(|until| until > OffsetDateTime::now_utc()))
}

async fn pending_kind(
    db: &Database,
    event: &Document,
    current: &Document,
    admins: &[String],
    uid: &str,
    requested: &str,
) -> Result<&'static str, StatusCode> {
    if requested == "waitlist" || record_full(event) {
        return Ok("waitlist");
    }
    let id = text(event, "sourceId");
    let inviter = text(current, "invitedByUserId");
    let pending = status(current) == "pending";
    let payment = text(current, "requestKind") == "payment";
    if pending && payment && payment_pending(db, id, uid).await? {
        return Ok("payment");
    }
    let mut approval = requested == "approval"
        || event.get_bool("approvalRequired") == Ok(true)
            && (current.is_empty() || status(current) != "accepted");
    if pending
        && (invitation(current)
            || current.get_bool("eventVipInvitation") == Ok(true)
                && !text(current, "eventVipAcceptedAtIso").is_empty())
    {
        let host=!inviter.is_empty()&&db.collection::<Document>("activityMembers").find_one(doc!{"ownerType":"event","ownerId":id,"userId":inviter,"status":"accepted","role":"Admin"}).projection(doc!{"_id":1}).await.map_err(|_|STORAGE)?.is_some();
        if invitation(current) {
            approval = !inviter.is_empty() && !host && !admins.iter().any(|a| a == inviter)
        } else if host {
            approval = false
        }
    }
    Ok(if approval {
        "approval"
    } else if payment {
        "payment"
    } else {
        "join"
    })
}

// A shared link has neither a confirmed booking nor a slot. The caller can only request admission.
pub async fn request_shared_join(
    db: &Database,
    user: &Document,
    id: &str,
    outbox: &impl NotificationDelivery,
) -> Result<bool, StatusCode> {
    let uid = text(user, "userId");
    let best = preferred_record(db, id)
        .await
        .map_err(|_| STORAGE)?
        .ok_or(StatusCode::FORBIDDEN)?;
    if best.get_str("workspaceGroupId").ok() != user.get_str("workspaceGroupId").ok() {
        return Err(StatusCode::FORBIDDEN);
    }
    let events = db.collection::<Document>("events");
    let event = events
        .find_one(doc! {"_id":best.get("_id")})
        .await
        .map_err(|_| STORAGE)?
        .ok_or(STORAGE)?;
    if !text(&event, "cancelledAtIso").is_empty() {
        return Err(StatusCode::CONFLICT);
    }
    if uid.is_empty()
        || text(&event, "creatorUserId") == uid
        || !event_member_allowed(db, "event.join", id, user)
            .await
            .map_err(|_| STORAGE)?
    {
        return Err(StatusCode::FORBIDDEN);
    }
    apply_join(db, user, event, outbox, None).await
}

#[derive(Default)]
struct JoinDecision {
    accept: bool,
    kind: &'static str,
    accepted: bool,
    promoted: Vec<String>,
    notice: Option<EventApproval>,
}

// Shared links and confirmed bookings use the same membership write.
// Only a checkout can ask for immediate acceptance.
pub(super) fn join_at_capacity(event: &Document, rows: &[Document], uid: &str) -> bool {
    let capacity = count(event, "capacityTotal");
    capacity > 0
        && distinct_ids(
            rows.iter()
                .filter(|row| occupies_capacity(row))
                .map(|row| text(row, "userId"))
                .filter(|u| *u != uid),
        )
        .len()
            >= capacity as usize
}
async fn apply_join(
    db: &Database,
    user: &Document,
    event: Document,
    outbox: &impl NotificationDelivery,
    decision: Option<&mut JoinDecision>,
) -> Result<bool, StatusCode> {
    let uid = text(user, "userId");
    let id = text(&event, "sourceId");
    let events = db.collection::<Document>("events");
    let _guard = event_join_lock(id).lock().await;
    let members = db.collection::<Document>("activityMembers");
    let mut filter = doc! {"ownerType":"event","ownerId":id,"userId":uid};
    let row = members
        .find_one(filter.clone())
        .await
        .map_err(|_| STORAGE)?;
    let new = row.is_none();
    let current = row.unwrap_or_default();
    let state = status(&current);
    if !new && state == "accepted" {
        if let Some(join) = decision {
            join.accepted = true;
        }
        return Ok(false);
    }
    if tournament_admission_locked(&event) {
        if decision.is_some() {
            return Ok(false);
        }
        return Err(StatusCode::FORBIDDEN);
    }
    let suppressed = state == "suppressed";
    if suppressed
        && (!matches!(
            text(&current, "statusBeforeSuppression"),
            "accepted" | "pending" | "I"
        ) || text(&current, "suppressionRootOwnerId").is_empty())
    {
        return Ok(false);
    }
    let mut admins = vec![text(&event, "creatorUserId").to_string()];
    admins.extend(profile_strings(&event, "admins"));
    let mut accepting = decision.as_ref().is_some_and(|d| d.accept);
    let mut kind = match &decision {
        None => pending_kind(db, &event, &current, &admins, uid, "").await?,
        Some(d) => match d.kind {
            "waitlist" | "approval" => d.kind,
            _ if text(&current, "requestKind") == "payment" => "payment",
            _ => "join",
        },
    };
    let mut rows: Vec<Document> = Vec::new();
    if accepting {
        rows=members.find(doc!{"ownerType":"event","ownerId":id}).projection(doc!{"ownerType":1,"userId":1,"role":1,"status":1,"pendingSource":1,"requestKind":1,"organizerOnly":1}).await.map_err(|_|STORAGE)?.try_collect().await.map_err(|_|STORAGE)?;
        if join_at_capacity(&event, &rows, uid) {
            accepting = false;
            kind = "waitlist";
        }
    }
    let now = iso(OffsetDateTime::now_utc());
    let mut next = doc! {"ownerType":"event","ownerId":id,"userId":uid,"status":"pending","pendingSource":"member","requestKind":kind,
    "actionAtIso":&now,"updatedDate":&now,"updatedUser":uid,"metAtIso":first_non_blank([text(&current,"metAtIso"),&now]),"metWhere":text(&current,"metWhere"),
    "statusBeforeSuppression":null,"suppressionRootOwnerId":null,"suppressedAtIso":null};
    let role = match text(&current, "role") {
        previous @ ("Admin" | "Manager") => previous.to_owned(),
        _ => role_of(
            &next,
            &event,
            &load_event_managers(db, id).await.map_err(|_| STORAGE)?,
        )
        .to_owned(),
    };
    next.insert("role", role);
    if accepting {
        next.insert("status", "accepted");
        next.insert("pendingSource", Bson::Null);
        next.insert("requestKind", Bson::Null);
    }
    let resolving = matches!(state, "pending" | "I") && invitation(&current);
    if resolving {
        accept(&mut next, &current, event.get("pricing"), &now)
    } else if new || state != "pending" {
        issue(&mut next, &current, false, None, &now)
    }
    if current.get_bool("eventVipInvitation") != Ok(true)
        || next.get_bool("eventVipInvitation") == Ok(false)
    {
        next.insert("invitedByUserId", Bson::Null);
    }
    if accepting {
        rows.push(next.clone());
    }
    if new {
        next.insert("_id", ObjectId::new());
        next.insert("syncKey", Uuid::new_v4().to_string());
        next.insert("createdDate", &now);
        next.insert("createdUser", uid);
        members
            .insert_one(next)
            .await
            .map_err(|err| match err.kind.as_ref() {
                ErrorKind::Write(WriteFailure::WriteError(e)) if e.code == 11000 => {
                    StatusCode::CONFLICT
                }
                _ => STORAGE,
            })?;
    } else {
        filter.insert("_id", current.get("_id"));
        filter.insert("status", current.get("status"));
        let saved = members
            .update_one(filter, doc! {"$set":next})
            .await
            .map_err(|_| STORAGE)?;
        if saved.matched_count != 1 {
            return Err(StatusCode::CONFLICT);
        }
    }
    if suppressed && stored_status(&event) != "T" {
        let overlay = doc! {"sourceId":id,"ownerUserId":uid,"status":"T","statusBeforeSuppression":{"$type":"string","$ne":""}};
        events.update_many(overlay,vec![doc!{"$set":{"status":{"$cond":[{"$eq":["$statusBeforeSuppression","DR"]},"DR","A"]},"statusBeforeSuppression":null,"trashedAtIso":null,"updatedDate":&now,"updatedUser":{"$literal":uid}}}]).await.map_err(|_|STORAGE)?;
    }
    super::event_participation_ticket::sync_participation(db, id, uid)
        .await
        .map_err(|_| STORAGE)?;
    let promoted = if accepting {
        super::event_waitlist::refresh_with_waitlist(db, &event, true, outbox)
            .await?
            .promoted
    } else {
        refresh_event_members(db, id, true)
            .await
            .map_err(|_| STORAGE)?;
        Vec::new()
    };
    let prior_approval =
        state == "pending" && !invitation(&current) && text(&current, "requestKind") != "payment";
    if !accepting && !prior_approval && kind != "payment" {
        notify_join_request_changed(outbox, &event, user, &admins, &now, false).await?;
    }
    if resolving {
        let inbox = Inbox {
            db: db.clone(),
            recipient: first_non_blank([text(user, "accountUserId"), uid])
                .unwrap_or(uid)
                .to_owned(),
            community: false,
            account: false.into(),
        };
        inbox.mark_event_invitation_resolved(id).await?;
    }
    if accepting && let Some(join) = decision {
        join.promoted = promoted;
        join.accepted = true;

        let mut notice = EventApproval {
            event,
            at: now,
            ..Default::default()
        };
        joined_audience(db, &mut notice, &rows, uid, resolving).await?;
        join.notice = Some(notice);
    }
    Ok(true)
}

use super::{
    activities_members::member_snapshot,
    event_slot_read_model::{generated_slot, refresh_event_slots, slot_parent},
};
use serde_json::{Value, json};

// Snapshot admission before the checkout basket is changed.
pub struct JoinPlan {
    pub event: Document,
    slot: Option<Document>,
    pub(crate) before: Document,
    pub initial_result: Option<Value>,
    pub kind: &'static str,
    pub pending: bool,
}

#[derive(Default)]
pub struct JoinOutcome {
    pub result: Value,
    pub notices: Vec<EventApproval>,
    pub changed: Vec<String>,
    pub promoted: Vec<String>,
    pub booking: Option<Document>,
}

pub(super) fn event_record_rank(row: &Document) -> (bool, bool, i64) {
    let owner = text(row, "ownerUserId");
    (
        !owner.is_empty() && owner == text(row, "creatorUserId"),
        text(row, "status") != "T" && row.get_bool("isTrashed") != Ok(true),
        count(row, "acceptedMembers"),
    )
}

pub async fn join_event_record(
    db: &Database,
    id: &str,
    slot: bool,
) -> Result<Option<Document>, StatusCode> {
    if id.is_empty() {
        return Ok(None);
    }
    let mut filter = doc! {"sourceId":id};
    if slot {
        filter.insert("status", "A");
    }
    let mut rows=db.collection::<Document>("events").find(filter).projection(doc!{
 "sourceId":1,"workspaceGroupId":1,"creatorUserId":1,"ownerUserId":1,"parentEventId":1,"admins":1,"title":1,"location":1,"updatedDate":1,"createdDate":1,"imageUrl":1,"blindMode":1,"avatar":1,
 "cancelledAtIso":1,"cancellationRefundsComplete":1,"visibility":1,"autoInviter":1,"status":1,"generated":1,"eventType":1,"isTrashed":1,"published":1,"slotsEnabled":1,"slotTemplates":1,"upcomingSlots":1,
 "startAtIso":1,"endAtIso":1,"approvalRequired":1,"pricing":1,"subEvents":1,"acceptedMemberUserIds":1,"acceptedMembers":1,"pendingMembers":1,"capacityTotal":1,"full":1}).await.map_err(|_|STORAGE)?;
    let mut best: Option<Document> = None;
    while let Some(row) = rows.try_next().await.map_err(|_| STORAGE)? {
        if slot {
            if generated_slot(&row) {
                return Ok(Some(row));
            }
            continue;
        }
        if best
            .as_ref()
            .is_none_or(|b| event_record_rank(&row) >= event_record_rank(b))
        {
            best = Some(row)
        }
    }
    Ok(best)
}

pub fn join_has(snapshot: &Document, key: &str, uid: &str) -> bool {
    snapshot
        .get_array(key)
        .is_ok_and(|ids| ids.iter().any(|id| id.as_str() == Some(uid)))
}
pub async fn join_snapshot(db: &Database, id: &str) -> Result<Document, StatusCode> {
    member_snapshot(db, "event", id, true)
        .await
        .map_err(|_| STORAGE)
}

pub fn join_result(
    event: &Document,
    snapshot: &Document,
    source: &str,
    slot: &str,
    membership: &str,
    reason: &str,
    session: &str,
    changed: bool,
) -> Value {
    let accepted = count(snapshot, "acceptedMembers");
    let pending = count(snapshot, "pendingMembers");
    let capacity = count(snapshot, "capacityTotal");
    let full = if slot_parent(event) {
        record_full(event)
    } else {
        event.get_bool("full") == Ok(true) || capacity > 0 && accepted >= capacity
    };
    json!({"sourceId":source,"slotSourceId":first_non_blank([slot]),"action":"join","membershipStatus":membership,"pendingReason":matches!(reason,"waitlist"|"approval").then_some(reason),"acceptedMembers":accepted,"pendingMembers":pending,"capacityTotal":accepted.max(capacity),"full":full,"paymentSessionId":first_non_blank([session]),"changed":changed,"reason":null,"counterDelta":null,"paymentStatus":null,"paymentUrl":null})
}
pub(super) fn event_bucket(event: &Document, snapshot: &Document, uid: &str) -> &'static str {
    let bucket = if join_has(snapshot, "invitedMemberUserIds", uid) {
        "invitations"
    } else if text(event, "creatorUserId") == uid || join_has(snapshot, "admins", uid) {
        "hosting"
    } else if join_has(snapshot, "pendingMemberUserIds", uid)
        || join_has(snapshot, "pendingRequestMemberUserIds", uid)
    {
        "pending"
    } else if join_has(snapshot, "acceptedMemberUserIds", uid) {
        "active"
    } else {
        return "";
    };
    if text(event, "status") == "T" || event.get_bool("isTrashed") == Ok(true) {
        "trash"
    } else {
        bucket
    }
}
fn join_counter_delta(event: &Document, before: &Document, after: &Document, uid: &str) -> Value {
    event_counter_delta(
        event,
        event_bucket(event, before, uid),
        event_bucket(event, after, uid),
    )
}
pub(super) fn event_counter_delta(event: &Document, prev: &str, next: &str) -> Value {
    event_activity_transition(event, event, prev, next, false)
}
pub(super) fn event_activity_transition(
    before: &Document,
    after: &Document,
    prev: &str,
    next: &str,
    chat_added: bool,
) -> Value {
    let draft = |event: &Document| {
        event.get_bool("published") == Ok(false)
            || super::event_ownership::stored_status(event) != "A"
    };
    let was_draft = prev == "hosting" && draft(before);
    let is_draft = next == "hosting" && draft(after);
    if prev == next && was_draft == is_draft && !chat_added {
        return Value::Null;
    }
    let mut counts = json!({"all":null,"active":null,"pending":null,"invitations":null,"hosting":null,"drafts":null,"trash":null});
    if prev != next && !prev.is_empty() {
        counts[prev] = json!(-1);
    }
    if prev != next && !next.is_empty() {
        counts[next] = json!(1);
    }
    if matches!(prev, "" | "trash") != matches!(next, "" | "trash") {
        counts["all"] = json!(if matches!(next, "" | "trash") { -1 } else { 1 });
    }
    if was_draft != is_draft {
        counts["drafts"] = json!(if is_draft { 1 } else { -1 });
    }
    let event = (prev != next || was_draft != is_draft).then_some(&counts);
    let chat = chat_added.then(
        || json!({"all":1,"event":1,"subEvent":null,"group":null,"service":null,"appSupport":null}),
    );
    json!({"game":null,"chats":chat_added.then_some(1),"invitations":counts["invitations"],"events":counts["active"],"hosting":counts["hosting"],"cars":null,"accommodation":null,"supplies":null,"tickets":null,"contacts":null,"feedback":null,"chat":chat,"event":event,"asset":null,"feedbackCounts":null,"adminJobs":null,"adminMetrics":null,"notifications":null})
}

pub async fn prepare_join(
    db: &Database,
    user: &Document,
    source: &str,
    slot: &str,
    session: &str,
    requested: &str,
) -> Result<JoinPlan, StatusCode> {
    let uid = text(user, "userId");
    let event = join_event_record(db, source, false)
        .await?
        .ok_or(StatusCode::NOT_FOUND)?;
    if uid.is_empty() {
        return Err(StatusCode::NOT_FOUND);
    }
    if event.get_str("workspaceGroupId").ok() != user.get_str("workspaceGroupId").ok() {
        return Err(StatusCode::FORBIDDEN);
    }
    if !text(&event, "cancelledAtIso").is_empty() {
        return Err(StatusCode::CONFLICT);
    }
    if !event_member_allowed(db, "event.join", source, user)
        .await
        .map_err(|_| STORAGE)?
    {
        return Err(StatusCode::FORBIDDEN);
    }
    let before = join_snapshot(db, source).await?;
    let pending = join_has(&before, "pendingMemberUserIds", uid)
        || join_has(&before, "pendingRequestMemberUserIds", uid);
    let mut plan = JoinPlan {
        event,
        before,
        pending,
        kind: "",
        slot: None,
        initial_result: None,
    };
    let creator = uid == text(&plan.event, "creatorUserId");
    if creator
        || !join_has(&plan.before, "acceptedMemberUserIds", uid)
            && tournament_admission_locked(&plan.event)
    {
        let mut result = join_result(
            &plan.event,
            &plan.before,
            source,
            slot,
            "unchanged",
            "",
            session,
            false,
        );
        if !creator {
            result["reason"] = json!("tournament-registration-closed");
        }
        plan.initial_result = Some(result);
        return Ok(plan);
    }
    let current = db
        .collection::<Document>("activityMembers")
        .find_one(doc! {"ownerType":"event","ownerId":source,"userId":uid})
        .await
        .map_err(|_| STORAGE)?
        .unwrap_or_default();
    plan.kind = pending_kind(
        db,
        &plan.event,
        &current,
        &profile_strings(&plan.before, "admins"),
        uid,
        requested,
    )
    .await?;
    plan.slot = join_event_record(db, slot, true).await?;
    if let Some(record) = &plan.slot {
        if record.get_str("workspaceGroupId").ok() != user.get_str("workspaceGroupId").ok()
            || text(record, "parentEventId") != source
        {
            return Err(StatusCode::FORBIDDEN);
        }
        if record_full(record) {
            plan.kind = "waitlist";
        }
    }
    Ok(plan)
}

impl JoinPlan {
    pub async fn apply(
        &self,
        db: &Database,
        user: &Document,
        outbox: &impl NotificationDelivery,
        confirmed: bool,
        session: &str,
    ) -> Result<JoinOutcome, StatusCode> {
        let mut out = JoinOutcome::default();
        if let Some(v) = &self.initial_result {
            out.result = v.clone();
            return Ok(out);
        }
        let source = text(&self.event, "sourceId");
        let slot = self
            .slot
            .as_ref()
            .map(|s| text(s, "sourceId"))
            .unwrap_or_default();
        let mut changed = false;
        let mut accepted = false;
        for record in std::iter::once(&self.event).chain(self.slot.iter()) {
            let mut decision = JoinDecision {
                accept: confirmed && !matches!(self.kind, "waitlist" | "approval"),
                kind: self.kind,
                ..Default::default()
            };
            changed = apply_join(db, user, record.clone(), outbox, Some(&mut decision)).await?;
            accepted = decision.accepted;
            out.promoted.extend(decision.promoted);
            if changed {
                out.changed.push(text(record, "sourceId").to_owned())
            }
            if let Some(notice) = decision.notice {
                out.notices.push(notice)
            }
        }
        if !slot.is_empty() {
            refresh_event_slots(db, source).await.map_err(|_| STORAGE)?
        }
        let after = join_snapshot(db, source).await?;
        let snapshot = if slot.is_empty() {
            &after
        } else {
            &join_snapshot(db, slot).await?
        };
        let event = self.slot.as_ref().unwrap_or(&self.event);
        let (status, reason) = if accepted {
            out.booking = Some(event.clone());
            ("accepted", "")
        } else {
            ("pending", self.kind)
        };
        out.result = join_result(
            event, snapshot, source, slot, status, reason, session, changed,
        );
        if (!slot.is_empty() || slot_parent(&self.event))
            && let Some(parent) = join_event_record(db, source, false).await?
        {
            out.result["full"] = json!(record_full(&parent));
        }
        if out.changed.iter().any(|id| id == source) {
            out.result["counterDelta"] =
                join_counter_delta(&self.event, &self.before, &after, text(user, "userId"));
        }
        Ok(out)
    }
}
