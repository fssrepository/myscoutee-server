use super::{
    activities_members::{
        member_id, member_snapshot, refresh_event_members, save_event_members, text,
    },
    event_invite_notification::notify_invitees,
};
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
    error::Result,
};
use myscoutee_base::{
    common::{first_non_blank, iso, sortable_date},
    domain::{
        accounts::{count, profile_strings},
        notifications::NotificationDelivery,
    },
};
use time::OffsetDateTime;

#[derive(Default)]
pub(super) struct WaitlistChange {
    pub promoted: Vec<String>,
    pub changed: usize,
}

// Called under event_join_lock. Existing invitations also reserve seats.
pub(super) async fn refresh_with_waitlist(
    db: &Database,
    event: &Document,
    single: bool,
    outbox: &impl NotificationDelivery,
) -> std::result::Result<WaitlistChange, StatusCode> {
    let id = text(event, "sourceId");
    let storage = StatusCode::SERVICE_UNAVAILABLE;
    let patch = member_snapshot(db, "event", id, true)
        .await
        .map_err(|_| storage)?;
    let actor = first_non_blank([text(event, "creatorUserId")]).unwrap_or("system");
    let mut change = WaitlistChange::default();
    if count(&patch, "pendingMembers") > 0
        && count(&patch, "capacityTotal") > 0
        && text(event, "cancelledAtIso").is_empty()
    {
        change = adjust_waitlist(db, id, actor, &patch, single)
            .await
            .map_err(|_| storage)?;
    }
    if change.changed > 0 {
        refresh_event_members(db, id, true).await
    } else {
        save_event_members(db, id, true, patch).await
    }
    .map_err(|_| storage)?;
    if !change.promoted.is_empty() {
        notify_invitees(outbox, event, &change.promoted, actor).await?;
    }
    Ok(change)
}

async fn adjust_waitlist(
    db: &Database,
    id: &str,
    actor: &str,
    patch: &Document,
    single: bool,
) -> Result<WaitlistChange> {
    let mut result = WaitlistChange::default();
    let accepted = profile_strings(patch, "acceptedMemberUserIds");
    let reserved = profile_strings(patch, "invitedMemberUserIds")
        .iter()
        .filter(|uid| !accepted.contains(uid))
        .count();
    let free = count(patch, "capacityTotal") - accepted.len() as i64 - reserved as i64;
    if free == 0 {
        return Ok(result);
    }
    let (kind, source, next, limit) = if free < 0 {
        ("waitlist-invite", "member", "waitlist", -free as usize)
    } else {
        (
            "waitlist",
            "admin",
            "waitlist-invite",
            if single { 1 } else { free as usize },
        )
    };
    let members = db.collection::<Document>("activityMembers");
    let mut filter = doc! {"ownerType":"event","ownerId":id,"status":"pending","requestKind":kind};
    let mut rows: Vec<Document> = members
        .find(filter.clone())
        .projection(doc! {"userId":1,"actionAtIso":1,"createdDate":1,"syncKey":1})
        .await?
        .try_collect()
        .await?;
    rows.sort_by(|a, b| {
        for k in ["actionAtIso", "createdDate"] {
            let order = sortable_date(text(a, k)).cmp(&sortable_date(text(b, k)));
            if !order.is_eq() {
                return order;
            }
        }
        text(a, "syncKey")
            .cmp(text(b, "syncKey"))
            .then_with(|| member_id(a).cmp(&member_id(b)))
    });
    if free < 0 {
        rows.reverse()
    }
    let set = doc! {"$set":{"requestKind":next,"pendingSource":source,"invitedByUserId":(free>0).then_some(actor),"updatedUser":actor,"updatedDate":iso(OffsetDateTime::now_utc())}};
    for row in rows {
        if result.changed == limit {
            break;
        }
        let uid = text(&row, "userId");
        if uid.is_empty() {
            continue;
        }
        filter.insert("_id", row.get("_id"));
        filter.insert("userId", uid);
        if members
            .update_one(filter.clone(), set.clone())
            .await?
            .modified_count
            == 0
        {
            continue;
        }
        result.changed += 1;
        if free > 0 {
            result.promoted.push(uid.to_owned())
        }
    }
    Ok(result)
}

pub(super) async fn sweep_waitlist(
    db: &Database,
    outbox: &impl NotificationDelivery,
    event: &Document,
) -> std::result::Result<usize, StatusCode> {
    use super::{event_join::join_snapshot, event_member_invites::event_join_lock};
    use crate::domain::{
        accounts::service::user_activity_counters::refresh_event_counters,
        affinity::service::affinity_recompute_task::event_members_changed,
    };
    let id = text(event, "sourceId");
    let _guard = event_join_lock(id).lock().await;
    let snapshot = join_snapshot(db, id).await?;
    if count(&snapshot, "capacityTotal") <= 0 {
        return Ok(0);
    }
    let actor = first_non_blank([text(event, "creatorUserId")]).unwrap_or("system");
    let storage = |_| StatusCode::SERVICE_UNAVAILABLE;
    let change = adjust_waitlist(db, id, actor, &snapshot, false)
        .await
        .map_err(storage)?;
    if change.changed == 0 {
        return Ok(0);
    }
    event_members_changed(db, id, actor)
        .await
        .map_err(storage)?;
    refresh_event_members(db, id, true).await.map_err(storage)?;
    if !change.promoted.is_empty() {
        refresh_event_counters(db, &change.promoted)
            .await
            .map_err(storage)?;
        notify_invitees(outbox, event, &change.promoted, actor).await?;
    }
    Ok(change.changed)
}
