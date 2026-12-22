use crate::domain::{
    accounts::service::user_activity_counters::refresh_event_source_counters,
    affinity::service::affinity_recompute_task::{asset_requests_changed, event_members_changed},
    assets::service::{
        asset_member_cleanup::remove_event_members, asset_requests::sync_requests_from_members,
        asset_scoped_members::replace_scoped_asset_members,
    },
    chat::service::resource_conversation::{post_system_message, sync_main_event_chat},
    events::{
        dto::activity_members_dtos::MembersReplaceRequest,
        service::{
            activity_member_replace::MemberReplacement, event_member_invites::event_join_lock,
        },
    },
    payments::service::event_payment_cancellation::Payments,
};
use axum::{
    Extension, Json,
    extract::{State, rejection::JsonRejection},
    http::StatusCode,
};
use myscoutee_base::{
    common::{iso, redis::Client},
    domain::{
        accounts::{AccountLogin, auth::Authenticated},
        administration::{AdminTelemetryEvent, service::admin_telemetry},
        chat::{controller::chats::ChatState, service::chat::Chats},
        notifications::Outbox,
    },
};
use std::sync::Arc;
use time::OffsetDateTime;

pub(super) async fn record_asset_requests(client: &Client, demo: bool, id: &str, owner: &str) {
    admin_telemetry::record(
        client,
        demo,
        None,
        AdminTelemetryEvent {
            event_key: "asset.requests.changed".into(),
            domain: "assets".into(),
            entity_id: id.into(),
            actor_user_id: owner.into(),
            amount: Some(1),
            ..Default::default()
        },
    )
    .await;
}

pub(super) async fn replace(
    Extension(payments): Extension<Payments>,
    State(login): State<Arc<AccountLogin>>,
    Extension(state): Extension<ChatState>,
    a: Authenticated,
    body: Result<Json<MembersReplaceRequest>, JsonRejection>,
) -> Result<(), StatusCode> {
    let q = body.map_err(|_| StatusCode::BAD_REQUEST)?.0;
    let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    let chat = state.for_profile(&a.db, &a.redis, a.demo, user);
    apply_member_replacement(&login.roles(a.demo).outbox, &chat, &payments, q).await
}

pub(super) async fn apply_member_replacement(
    outbox: &Outbox<'_>,
    chat: &Chats<'_>,
    payments: &Payments,
    q: MembersReplaceRequest,
) -> Result<(), StatusCode> {
    let db = chat.db;
    let user = chat.profile;
    let actor = user.get_str("userId").unwrap_or_default().trim();
    let event = q.event_id.as_deref().unwrap_or_default().trim();
    let stage = q.sub_event_id.as_deref().unwrap_or_default().trim();
    let id = q.owner.id.trim();
    let storage = |_| StatusCode::SERVICE_UNAVAILABLE;
    if q.owner.kind.trim() == "asset" && !id.is_empty() && !event.is_empty() && !stage.is_empty() {
        let change = replace_scoped_asset_members(
            db,
            id,
            event,
            stage,
            actor,
            q.members.as_deref().unwrap_or_default(),
        )
        .await?;
        change.notify(db, event, stage, actor, outbox).await?;
        let owner = change.after.get_str("ownerUserId").unwrap_or_default();
        record_asset_requests(chat.redis, chat.demo, id, owner).await;
        return Ok(());
    }
    // Serialize the entire change with joins and waitlist promotions.
    let _guard = if q.owner.kind.trim() == "event" {
        Some(event_join_lock(id).lock().await)
    } else {
        None
    };
    let Some(p) = MemberReplacement::prepare(db, user, q).await? else {
        return Ok(());
    };
    let id = &p.id;
    let c = p.build(&iso(OffsetDateTime::now_utc()))?;
    if p.kind == "event" && p.can_manage && !c.removed.is_empty() {
        let targets: Vec<_> = c
            .removed
            .iter()
            .filter(|uid| uid.as_str() != actor)
            .cloned()
            .collect();
        payments
            .queue(outbox, id, &targets, actor)
            .await
            .map_err(storage)?;
    }
    if !c.members.is_empty() {
        p.save(db, &c).await?;
        match p.kind.as_str() {
            "event" => event_members_changed(db, id, actor)
                .await
                .map_err(storage)?,
            "asset" => asset_requests_changed(db, id, actor)
                .await
                .map_err(storage)?,
            _ => {}
        }
        admin_telemetry::record(
            chat.redis,
            chat.demo,
            None,
            AdminTelemetryEvent {
                event_key: "event.members.changed".into(),
                domain: p.kind.clone(),
                entity_id: id.clone(),
                actor_user_id: actor.into(),
                amount: Some(c.members.len() as i64),
                ..Default::default()
            },
        )
        .await;
    }
    match p.kind.as_str() {
        "asset" => {
            if !p.source.is_empty() {
                sync_requests_from_members(db, &p.source, &c.members)
                    .await
                    .map_err(storage)?;
            }
        }
        "event" => {
            let synced = remove_event_members(db, id, &c.removed, user, &c.at, outbox)
                .await
                .map_err(storage)?;
            for (asset, owner) in synced {
                record_asset_requests(chat.redis, chat.demo, &asset, &owner).await;
            }
            let delivery = p.finish_event(db, &c, outbox).await?;

            if !delivery.users.is_empty() {
                sync_main_event_chat(chat, &p.source, &delivery.users).await?;
            }
            for (body, kind) in delivery.messages {
                post_system_message(chat, id, &body, kind).await?;
            }
            refresh_event_source_counters(db, id).await?;
        }
        _ => p.refresh_parent(db).await.map_err(storage)?,
    }
    Ok(())
}
