use super::{
    activities_members::{
        invitation, member_event, member_snapshot, role_of, save_event_members, status, text,
    },
    event_invite_notification::notify_event_member_status,
    event_member_actions::{
        EventMemberStatus, deleted_member_fields, member_display_name, tournament_rooms,
    },
    event_member_invites::event_join_lock,
    event_participation_ticket::reconcile_participation,
    event_waitlist::refresh_with_waitlist,
};
use crate::domain::{
    access::security::member_policy_facts::{can_apply_event_member_action, can_manage_members},
    assets::service::asset_member_cleanup::remove_event_members,
    payments::service::event_payment_cancellation::queue_admin_removals,
};
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
};
use myscoutee_base::{
    common::{distinct_ids, iso},
    domain::{
        accounts::profile_strings,
        notifications::{NotificationDelivery, service::user_notification::Inbox},
    },
};
use std::collections::{HashMap, HashSet};
use time::OffsetDateTime;
const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;

pub struct RemovalRoom {
    pub event: Document,
    pub accepted: Vec<String>,
    pub removed: bool,
}

#[derive(Default)]
pub struct EventRemoval {
    pub change: EventMemberStatus,
    pub pending: bool,
    pub repair: bool,
    pub applied: bool,
    pub successor: String,
    pub sources: Vec<String>,
    pub announce: bool,
    pub promoted: Vec<String>,
    pub chat_users: Vec<String>,
    pub tournament: Vec<RemovalRoom>,
    pub assets: HashMap<String, String>,
}

async fn remove_tournament_participation(
    db: &Database,
    id: &str,
    target: &str,
    actor: &str,
    now: &str,
) -> Result<Vec<RemovalRoom>, StatusCode> {
    let rooms = tournament_rooms(db, id).await?;
    if rooms.is_empty() {
        return Ok(Vec::new());
    }
    let members = db.collection::<Document>("activityMembers");
    let filter = doc! {"ownerType":"event","ownerId":{"$in":&rooms},"userId":target,"status":{"$nin":["deleted","suppressed","removed"]}};
    let affected = members
        .distinct("ownerId", filter.clone())
        .await
        .map_err(|_| STORAGE)?;
    if affected.is_empty() {
        return Ok(Vec::new());
    }
    let mut patch = deleted_member_fields(actor, now);
    patch.insert("status", "removed");
    members
        .update_many(filter, doc! {"$set":patch})
        .await
        .map_err(|_| STORAGE)?;
    let mut result = Vec::new();
    for room in rooms {
        let snapshot = member_snapshot(db, "event", &room, true)
            .await
            .map_err(|_| STORAGE)?;
        let accepted = profile_strings(&snapshot, "acceptedMemberUserIds");
        save_event_members(db, &room, false, snapshot)
            .await
            .map_err(|_| STORAGE)?;
        if !accepted.is_empty() {
            let event = member_event(db, &room, true).await.map_err(|_| STORAGE)?;
            if !event.is_empty() {
                result.push(RemovalRoom {
                    event,
                    accepted,
                    removed: affected.iter().any(|id| id.as_str() == Some(room.as_str())),
                });
            }
        }
    }
    Ok(result)
}

pub(super) async fn removal_audience(
    db: &Database,
    id: &str,
    result: &mut EventRemoval,
) -> mongodb::error::Result<()> {
    let snapshot = member_snapshot(db, "event", id, false).await?;
    result.change.accepted = profile_strings(&snapshot, "acceptedMemberUserIds");
    let users: Vec<_> = db
        .collection::<Document>("activityMembers")
        .find(doc! {"ownerType":"event","ownerId":id})
        .projection(doc! {"userId":1,"status":1})
        .await?
        .try_collect()
        .await?;
    result.chat_users = distinct_ids(
        users
            .iter()
            .filter(|row| status(row) == "accepted")
            .map(|row| text(row, "userId")),
    );
    Ok(())
}

pub async fn remove_managed_event_member(
    db: &Database,
    user: &Document,
    id: &str,
    target: &str,
    demo: bool,
    outbox: &impl NotificationDelivery,
) -> Result<Option<EventRemoval>, StatusCode> {
    let actor = text(user, "userId");
    if [id, actor, target].contains(&"") || actor == target {
        return Err(StatusCode::BAD_REQUEST);
    }
    let _guard = event_join_lock(id).lock().await;
    let event = member_event(db, id, true).await.map_err(|_| STORAGE)?;
    let workspace = text(user, "workspaceGroupId");
    if event.is_empty() || text(&event, "workspaceGroupId") != workspace {
        return Err(StatusCode::FORBIDDEN);
    }
    let members = db.collection::<Document>("activityMembers");
    let mut filter = doc! {"ownerType":"event","ownerId":id,"userId":target};
    let current = members
        .find_one(filter.clone())
        .await
        .map_err(|_| STORAGE)?
        .unwrap_or_default();
    let state = status(&current);
    let invited = state == "pending" && invitation(&current);
    let inviter = invited && text(&current, "invitedByUserId") == actor;
    let owner_override = text(&event, "creatorUserId") == actor
        && state == "accepted"
        && role_of(&current, &event, &HashSet::new()) == "Admin";
    if !inviter
        && !owner_override
        && !can_apply_event_member_action(
            db,
            "event.member.remove",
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
    if current.is_empty() || state == "deleted" || invited && !inviter {
        return Ok(None);
    }
    let mut manage = can_manage_members(db, "event", id, actor, workspace)
        .await
        .map_err(|_| STORAGE)?;
    if !manage && inviter {
        manage=members.find_one(doc!{"ownerType":"event","ownerId":id,"userId":actor,"status":"accepted","role":"Manager"}).await.map_err(|_|STORAGE)?.is_some();
    }
    let users = [target.to_string()];
    if manage || owner_override {
        queue_admin_removals(db, demo, id, &users, actor)
            .await
            .map_err(|_| STORAGE)?;
    }
    let at = iso(OffsetDateTime::now_utc());
    for k in ["_id", "status", "role"] {
        filter.insert(k, current.get(k));
    }
    let saved = members
        .update_one(filter, doc! {"$set":deleted_member_fields(actor,&at)})
        .await
        .map_err(|_| STORAGE)?;
    if saved.matched_count == 0 {
        return Err(StatusCode::CONFLICT);
    }
    let pending = state == "pending";
    let announce = state == "accepted";
    let mut change = EventMemberStatus {
        event,
        at,
        action: "removed",
        description: "removed from",
        name: String::new(),
        accepted: Vec::new(),
        rooms: Vec::new(),
    };
    let mut tournament = Vec::new();
    if announce {
        change.name = member_display_name(db, target).await?;
        tournament = remove_tournament_participation(db, id, target, actor, &change.at).await?;
    }
    let assets = if pending {
        HashMap::new()
    } else {
        remove_event_members(db, id, &users, user, &change.at, outbox)
            .await
            .map_err(|_| STORAGE)?
    };
    let waiting = refresh_with_waitlist(db, &change.event, true, outbox).await?;
    let mut result = EventRemoval {
        change,
        pending,
        announce,
        promoted: waiting.promoted,
        repair: false,
        applied: true,
        successor: String::new(),
        sources: Vec::new(),
        chat_users: Vec::new(),
        tournament,
        assets,
    };
    if pending {
        if invited {
            Inbox {
                db: db.clone(),
                recipient: target.to_owned(),
                community: false,
                account: false.into(),
            }
            .mark_event_invitation_resolved(id)
            .await?;
        }
    } else {
        reconcile_participation(db, id, None)
            .await
            .map_err(|_| STORAGE)?;
        removal_audience(db, id, &mut result)
            .await
            .map_err(|_| STORAGE)?;
        if announce {
            notify_event_member_status(outbox, &result.change, target, actor).await?;
        }
    }
    Ok(Some(result))
}
