use super::{
    community_group_actions::{action_group, member_action},
    community_group_admission::{change_pending, find_member, join, new_member, visible_group},
    community_group_members::invite,
};
use crate::domain::{
    accounts::repository::community_group_profiles::{activate, workspace},
    events::service::community_membership::register,
    groups::{api::base_groups::base_id, mapper::community_group_mapper::text},
};
use axum::http::StatusCode;
use mongodb::{
    Database,
    bson::{Bson, Document},
};
use myscoutee_base::domain::notifications::NotificationDelivery;

async fn activate_and_join_base(
    db: &Database,
    account: &Document,
    id: &str,
    outbox: &impl NotificationDelivery,
) -> Result<Document, StatusCode> {
    let uid = text(account, "userId");
    let (_, _, profile) = workspace(db, uid, id).await?;
    activate(db, uid, id.into()).await?;
    let (g, m) = visible_group(db, id, uid).await?;
    if !m.is_some_and(|m| text(&m, "status") == "accepted") {
        return Err(StatusCode::FORBIDDEN);
    }
    if let Some(base) = base_id(text(&g, "groupType")).filter(|base| *base != id) {
        join(db, account, base, outbox).await?;
    }
    Ok(profile)
}

pub async fn claim_integration_invite(
    db: &Database,
    link: &Document,
    owner: &Document,
    recipient: &Document,
    outbox: &impl NotificationDelivery,
) -> Result<(), StatusCode> {
    let uid = text(recipient, "userId");
    let id = text(link, "eventId");
    if text(link, "ownerType") != "community"
        || text(link, "claimedUserId") != uid
        || recipient.get_str("workspaceGroupId").is_ok()
    {
        return Err(StatusCode::FORBIDDEN);
    }
    invite(db, owner, id, &[uid.to_owned()], outbox).await?;
    let m = find_member(db, id, uid)
        .await?
        .ok_or(StatusCode::CONFLICT)?;
    if text(&m, "status") != "accepted" {
        let actor = if text(&m, "requestKind") == "invite" {
            recipient
        } else {
            owner
        };
        member_action(db, actor, id, uid, "accept", outbox).await?;
    }
    activate_and_join_base(db, recipient, id, outbox).await?;
    Ok(())
}

pub async fn claim_event_invite(
    db: &Database,
    id: &str,
    inviter: &Document,
    recipient: &Document,
    outbox: &impl NotificationDelivery,
) -> Result<Document, StatusCode> {
    let g = action_group(db, id).await?;
    let account = text(inviter, "accountUserId");
    let uid = text(recipient, "userId");
    if text(inviter, "workspaceGroupId") != id
        || account.is_empty()
        || recipient.get_str("workspaceGroupId").is_ok()
        || matches!(text(&g, "lifecycleStatus"), "deleted" | "under-review")
        || !matches!(g.get("moderationStatus"), None | Some(Bson::Null))
            && text(&g, "moderationStatus") != "accepted"
        || g.get_document("policy")
            .and_then(|p| p.get_bool("workspace"))
            != Ok(true)
    {
        return Err(StatusCode::FORBIDDEN);
    }
    if !find_member(db, id, account)
        .await?
        .is_some_and(|host| text(&host, "status") == "accepted")
    {
        return Err(StatusCode::FORBIDDEN);
    }
    let m = find_member(db, id, uid).await?;
    let status = m.as_ref().map(|m| text(m, "status")).unwrap_or_default();
    if status == "blocked"
        || status == "pending"
            && m.as_ref()
                .is_some_and(|m| text(m, "communityAction") == "restore")
    {
        return Err(StatusCode::FORBIDDEN);
    }
    if status != "accepted" {
        let next = new_member(&g, uid, "Member", "pending", "invite", account);
        register(db, next, m.as_ref()).await?;
        if status != "pending" {
            change_pending(db, id, 1).await?;
        }
        member_action(db, recipient, id, uid, "accept", outbox).await?;
    }
    activate_and_join_base(db, recipient, id, outbox).await
}
