use super::{
    integration_event_query::owned_event,
    integration_participant_invite::{INVITES, digest},
};
use crate::domain::{
    access::security::member_policy_facts::event_member_allowed,
    events::service::{
        event_join::request_shared_join, event_member_invites::claim_event_member,
        event_ownership::stored_status,
    },
    groups::service::{
        community_group_invites::{claim_event_invite, claim_integration_invite},
        community_group_members::require_admin,
        community_group_reads::actor,
    },
};
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
};
use myscoutee_base::{
    common::{iso, parse_instant},
    domain::{
        accounts::profile_strings, chat::mapper::chat::text, notifications::NotificationDelivery,
    },
};
use serde_json::{Value, json};
use time::OffsetDateTime;

pub(super) const EXTERNAL_IDS: &str = "integrationExternalIds";
const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;

pub struct ClaimResult {
    pub response: Value,
    pub changed_user: Option<String>,
    pub invited_by: Option<String>,
}

async fn bind_participant(
    db: &Database,
    invite: &mut Document,
    uid: &str,
) -> Result<(), StatusCode> {
    if invite
        .get_str("claimedUserId")
        .is_ok_and(|bound| bound != uid)
    {
        return Err(StatusCode::CONFLICT);
    }
    if invite.get_bool("reusable") != Ok(true) {
        let owner = text(invite, "ownerUserId");
        let participant = text(invite, "participantId");
        let key = digest(&format!("{owner}\nparticipant\n{participant}"));
        let now = iso(OffsetDateTime::now_utc());
        let mappings = db.collection::<Document>(EXTERNAL_IDS);
        let filter = doc! {"_id":key};
        let row = doc! {"ownerUserId":owner,"resourceType":"participant","externalId":participant,"internalId":uid,"createdAtIso":&now};
        let mapping =
            super::integration_participant_invite::insert_or_load(&mappings, filter, row).await?;
        if !mapping.is_some_and(|row| text(&row, "internalId") == uid) {
            return Err(StatusCode::CONFLICT);
        }
        let result = db
            .collection::<Document>(INVITES)
            .update_one(
                doc! {"_id":invite.get("_id"),"claimedUserId":{"$in":[null,uid]}},
                doc! {"$set":{"claimedUserId":uid,"claimedAtIso":now}},
            )
            .await
            .map_err(|_| STORAGE)?;
        if result.matched_count != 1 {
            return Err(StatusCode::CONFLICT);
        }
    }
    invite.insert("claimedUserId", uid);
    Ok(())
}

async fn claim_record(
    db: &Database,
    invite: &Document,
    owner: &Document,
) -> Result<Document, StatusCode> {
    let id = text(invite, "eventId");
    let events = db.collection::<Document>("events");
    if invite.get_bool("reusable") != Ok(true) {
        return events
            .find_one(owned_event(text(invite, "ownerUserId"), id))
            .await
            .map_err(|_| STORAGE)?
            .ok_or(StatusCode::NOT_FOUND);
    }
    let mut rows = events
        .find(doc! {"sourceId":id,"workspaceGroupId":owner.get("workspaceGroupId")})
        .await
        .map_err(|_| STORAGE)?;
    let mut first = None;
    while let Some(row) = rows.try_next().await.map_err(|_| STORAGE)? {
        if stored_status(&row) == "T" {
            continue;
        }
        let uid = text(&row, "ownerUserId");
        if !uid.is_empty()
            && (text(&row, "creatorUserId") == uid
                || profile_strings(&row, "admins").iter().any(|u| u == uid))
        {
            return Ok(row);
        }
        first.get_or_insert(row);
    }
    first.ok_or(StatusCode::NOT_FOUND)
}

async fn ended(db: &Database, event: &Document) -> Result<bool, StatusCode> {
    if event.get_bool("expired") == Ok(true) {
        return Ok(true);
    }
    let end = text(event, "endAtIso");
    if !end.trim().is_empty() && parse_instant(end).ok_or(STORAGE)? <= OffsetDateTime::now_utc() {
        return Ok(true);
    }
    if text(event, "mode") != "Mingle" {
        return Ok(false);
    }
    Ok(db
        .collection::<Document>("activityMingleSessions")
        .find_one(doc! {"eventId":event.get("sourceId"),"status":"COMPLETED"})
        .projection(doc! {"_id":1})
        .await
        .map_err(|_| STORAGE)?
        .is_some())
}

pub async fn claim(
    db: &Database,
    user: &Document,
    token: &str,
    outbox: &impl NotificationDelivery,
) -> Result<ClaimResult, StatusCode> {
    if text(user, "userId").is_empty() {
        return Err(StatusCode::UNAUTHORIZED);
    }
    if token.len() != 43
        || !token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err(StatusCode::NOT_FOUND);
    }
    let mut invite = db
        .collection::<Document>(INVITES)
        .find_one(doc! {"tokenHash":digest(token)})
        .await
        .map_err(|_| STORAGE)?
        .ok_or(StatusCode::NOT_FOUND)?;
    let id = text(&invite, "eventId").to_owned();
    let community = text(&invite, "ownerType") == "community";
    let reusable = invite.get_bool("reusable") == Ok(true);
    let users = db.collection::<Document>("users");
    let owner = users
        .find_one(doc! {"userId":invite.get("ownerUserId")})
        .await
        .map_err(|_| STORAGE)?
        .unwrap_or_default();
    if owner.is_empty() && (community || reusable) {
        return Err(StatusCode::NOT_FOUND);
    }
    if community {
        require_admin(db, &owner, &id).await?;
        let account = actor(db, user).await?;
        bind_participant(db, &mut invite, text(&account, "userId")).await?;
        claim_integration_invite(db, &invite, &owner, &account, outbox).await?;
        return Ok(ClaimResult {
            response: json!({"eventId":null,"invitationAvailable":true,"groupId":id,"workspaceGroupId":null}),
            changed_user: None,
            invited_by: None,
        });
    }
    let event = claim_record(db, &invite, &owner).await?;
    let expired = ended(db, &event).await?;
    let selected;
    let recipient = if let Some(workspace) =
        event.get_str("workspaceGroupId").ok().filter(|_| !expired)
    {
        let account = actor(db, user).await?;
        // A bound link must match this account before it can grant workspace membership.
        if let Ok(bound) = invite.get_str("claimedUserId") {
            users.find_one(doc!{"workspaceGroupId":workspace,"accountUserId":account.get("userId"),"userId":bound}).projection(doc!{"_id":1}).await.map_err(|_|STORAGE)?.ok_or(StatusCode::CONFLICT)?;
        }
        if owner.is_empty() {
            return Err(StatusCode::NOT_FOUND);
        }
        selected = claim_event_invite(db, workspace, &owner, &account, outbox).await?;
        &selected
    } else {
        user
    };
    let allowed = !expired
        && event_member_allowed(db, "event.member.invite", &id, &owner)
            .await
            .map_err(|_| STORAGE)?;
    if !expired && !allowed && !reusable {
        return Err(StatusCode::FORBIDDEN);
    }
    let uid = text(recipient, "userId");
    bind_participant(db, &mut invite, uid).await?;
    let changed = if expired {
        false
    } else if allowed {
        claim_event_member(db, &invite, &event, uid).await?
    } else {
        request_shared_join(db, recipient, &id, outbox).await?
    };
    Ok(ClaimResult {
        response: json!({"eventId":id,"invitationAvailable":!expired,"groupId":null,"workspaceGroupId":event.get_str("workspaceGroupId").ok()}),
        changed_user: changed.then(|| uid.to_owned()),
        invited_by: (changed && allowed).then(|| text(&owner, "userId").to_owned()),
    })
}
