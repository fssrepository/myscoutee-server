use super::super::{
    dto::navigator_contacts_dtos::ContactChatAccessCommand,
    repository::{contact_chat_access_operations as repo, navigator_contacts::saved_contacts},
};
use super::navigator_contacts::{available_peer, chat_contact, contact_users};
use axum::http::StatusCode;
use mongodb::error::{ErrorKind, WriteFailure};
use myscoutee_base::{
    common::{
        changes::{Changes, Subscription},
        iso,
    },
    domain::{
        accounts::AccountLogin,
        chat::{Change, Permissions, pair_id},
        notifications::{NotificationDelivery, NotificationIntent, Outbox},
    },
};
use repo::Operation;
use std::{collections::HashSet, sync::Arc};
use time::OffsetDateTime;
const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;

pub async fn change_access(
    outbox: &Outbox<'_>,
    actor: &str,
    target: &str,
    command: ContactChatAccessCommand,
) -> Result<(), StatusCode> {
    if actor.is_empty() || actor == "anonymousUser" {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let target = target.trim();
    let db = outbox.db;
    let users = contact_users(db, HashSet::from([actor, target]))
        .await
        .map_err(|_| STORAGE)?;
    let (Some(owner), Some(peer)) = (users.get(actor), users.get(target)) else {
        return Err(StatusCode::NOT_FOUND);
    };
    if actor == target || !available_peer(owner, peer) {
        return Err(StatusCode::NOT_FOUND);
    }
    let id = pair_id(actor, target);
    for op in repo::pending(db, Some(&id)).await.map_err(|_| STORAGE)? {
        process(outbox, &op).await?;
    }
    let current = Permissions(db).by_id(&id).await.map_err(|_| STORAGE)?;
    let (left, right) = if actor.encode_utf16().lt(target.encode_utf16()) {
        (actor, target)
    } else {
        (target, actor)
    };
    let mut draft = Change {
        id,
        left_user_id: left.into(),
        right_user_id: right.into(),
        version: current.as_ref().and_then(|v| v.version),
        ..Default::default()
    };
    let now = iso(OffsetDateTime::now_utc());
    match command.action.as_deref().unwrap_or_default().trim() {
        "request" => {
            if !saved_contacts(db, actor, &[target])
                .await
                .map_err(|_| STORAGE)?
            {
                return Err(StatusCode::FORBIDDEN);
            }
            if current.is_some_and(|v| v.status != "rejected") {
                return Ok(());
            }
            draft.requested_by = actor.into();
            draft.status = "pending".into();
            draft.requested_at_iso = now;
        }
        action @ ("approve" | "reject") => {
            let Some(current) = current.filter(|v| v.requested_by != actor) else {
                return Err(StatusCode::FORBIDDEN);
            };
            draft.status = if action == "approve" {
                "approved"
            } else {
                "rejected"
            }
            .into();
            if draft.status == current.status {
                return Ok(());
            }
            if current.status != "pending"
                || current.version.is_none()
                || current.version != command.version
            {
                return Err(StatusCode::CONFLICT);
            }
            draft.requested_by = current.requested_by;
            draft.requested_at_iso = current.requested_at_iso;
            draft.decided_at_iso = Some(now);
        }
        _ => return Err(StatusCode::BAD_REQUEST),
    }
    let contact = chat_contact(
        peer,
        &draft.requested_at_iso,
        draft.decided_at_iso.as_deref(),
    );
    let op=repo::accept(db,actor,target,owner.get_str("workspaceGroupId").ok(),&draft,&contact).await.map_err(|err|{
  if matches!(err.kind.as_ref(),ErrorKind::Write(WriteFailure::WriteError(w)) if w.code==11000){StatusCode::CONFLICT}else{STORAGE}
 })?.ok_or(StatusCode::CONFLICT)?;
    process(outbox, &op).await
}

async fn process(outbox: &Outbox<'_>, candidate: &Operation) -> Result<(), StatusCode> {
    match candidate.state.as_str() {
        "complete" => return Ok(()),
        "pending" => {}
        _ => return Err(StatusCode::CONFLICT),
    }
    let op = repo::claim(outbox.db, &candidate.id)
        .await
        .map_err(|_| STORAGE)?
        .ok_or(STORAGE)?;
    if op.state == "complete" {
        return Ok(());
    }
    let result = apply(outbox, &op).await;
    op.finish(
        outbox.db,
        result.is_ok(),
        result == Err(StatusCode::CONFLICT),
    )
    .await
    .map_err(|_| STORAGE)?;
    result
}
async fn apply(outbox: &Outbox<'_>, op: &Operation) -> Result<(), StatusCode> {
    let db = outbox.db;
    let receipt = if let Some(value) = &op.receipt {
        value.clone()
    } else {
        let users = contact_users(db, HashSet::from([op.actor.as_str(), op.target.as_str()]))
            .await
            .map_err(|_| STORAGE)?;
        let (Some(owner), Some(peer)) = (users.get(&op.actor), users.get(&op.target)) else {
            return Err(STORAGE);
        };
        if !available_peer(owner, peer)
            || !available_peer(peer, owner)
            || owner.get_str("workspaceGroupId").ok() != op.workspace.as_deref()
        {
            return Err(STORAGE);
        }
        let mut draft = op.change.clone();
        draft.id = op.pair_id.clone();
        let saved = Permissions(db).save(draft.clone()).await.map_err(|error| {
            if error.downcast_ref::<mongodb::error::Error>().is_some() {
                STORAGE
            } else {
                StatusCode::CONFLICT
            }
        })?;
        draft.version = saved.version;
        op.remember(db, &draft).await.map_err(|_| STORAGE)?;
        draft
    };
    op.apply_accounts(db, &receipt).await.map_err(|_| STORAGE)?;
    let status = if receipt.status == "pending" {
        "requested"
    } else {
        &receipt.status
    };
    let kind = format!("contact-chat-{status}");
    let message = format!("notification.kind.{kind}.message");
    let notice = NotificationIntent {
        r#type: kind.clone(),
        entity_type: "contact".into(),
        entity_id: op.pair_id.clone(),
        recipient_scope: "users".into(),
        recipient_user_ids: vec![op.target.clone()],
        title: "MyScoutee".into(),
        body: message.clone(),
        click_url: "/game".into(),
        icon_url: "/assets/logo/heart.webp".into(),
        badge_url: "/assets/logo/heart.webp".into(),
        tag: format!("{kind}-{}", op.pair_id),
        created_user: op.actor.clone(),
        payload: [
            ("notification_message_key".into(), message),
            ("senderUserId".into(), op.actor.clone()),
            ("contactUserId".into(), op.actor.clone()),
            (
                "requestVersion".into(),
                receipt.version.ok_or(STORAGE)?.to_string(),
            ),
        ]
        .into(),
    };
    let scoped = Outbox {
        group: op.workspace.as_deref(),
        ..*outbox
    };
    scoped
        .enqueue_once(&format!("contact-access:{}", op.id), &notice)
        .await
        .map_err(|_| STORAGE)?;
    Ok(())
}
pub fn watch(stream: &Changes, login: Arc<AccountLogin>, demo: bool) {
    stream.watch(Subscription {
        name: "contact-access",
        collections: vec![repo::OPERATIONS],
        fields: vec!["state", "nextAttemptAt", "leaseUntil"],
        before_wakeup: None,
        disconnect: None,
        run: Arc::new(move || {
            let login = login.clone();
            Box::pin(async move {
                let outbox = login.roles(demo).outbox;
                for op in repo::pending(outbox.db, None).await? {
                    let _ = process(&outbox, &op).await;
                }
                repo::next_attempt(outbox.db).await
            })
        }),
    })
}
