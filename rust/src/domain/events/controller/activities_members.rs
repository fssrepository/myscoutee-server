use crate::domain::payments::service::event_payment_cancellation::Payments;
use crate::domain::{
    accounts::service::home_user_profile::game_card,
    events::{
        dto::activity_members_dtos::{MemberOwner, MembersRequest, SummariesRequest},
        service::{activities_members, activity_member_page},
    },
    groups::service::{community_group_members as groups, community_group_reads::actor},
};
use crate::domain::{
    events::dto::activity_members_dtos::MemberActionRequest,
    groups::service::community_group_actions::member_action,
};
use axum::Extension;
use axum::{
    Json, Router,
    extract::{Query, State, rejection::JsonRejection},
    http::StatusCode,
    routing::{get, post},
};
use mongodb::bson::Document;
use myscoutee_base::domain::accounts::{AccountLogin, auth::Authenticated};
use myscoutee_base::domain::chat::controller::chats::{ChatState, chats};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

pub fn routes(login: Arc<AccountLogin>, state: ChatState, payments: Payments) -> Router {
    Router::new()
        .route(
            "/activities/events/invite-candidates",
            post(super::activities_invite_candidates::candidates),
        )
        .route("/activities/events/members", get(list))
        .route(
            "/activities/events/members/replace",
            post(super::activity_member_replace::replace),
        )
        .route("/activities/events/members/summaries", post(summaries))
        .route("/activities/events/members/sync", post(sync))
        .route("/activities/events/members/invite", post(invite))
        .route("/activities/events/members/action", post(action))
        .layer(Extension(payments))
        .layer(Extension(state))
        .with_state(login)
}

type Response = Result<Json<Value>, StatusCode>;
type Body<T> = Result<Json<T>, JsonRejection>;

async fn account(a: &Authenticated) -> Result<Document, StatusCode> {
    actor(
        &a.db,
        a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?,
    )
    .await
}

async fn summaries(a: Authenticated, body: Body<SummariesRequest>) -> Response {
    let req = body.map_err(|_| StatusCode::BAD_REQUEST)?.0;
    let mut user = None;
    let mut rows = vec![];
    for o in req.owners {
        if o.kind == "community" {
            if user.is_none() {
                user = Some(account(&a).await?);
            }
            rows.push(groups::summary(&a.db, user.as_ref().unwrap(), &o.id).await?);
        } else {
            let viewer = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
            if let Some(summary) = activities_members::summary(&a.db, viewer, &o)
                .await
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
            {
                rows.push(summary);
            }
        }
    }
    Ok(Json(json!(rows)))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct List {
    owner_type: String,
    owner_id: String,
    pending_only: Option<bool>,
    event_id: Option<String>,
    sub_event_id: Option<String>,
    asset_request_id: Option<String>,
}
async fn load_rows(
    a: &Authenticated,
    q: &MembersRequest,
    pending: bool,
    sync: bool,
) -> Result<Vec<Value>, StatusCode> {
    if q.owner.kind == "community" {
        if q.owner.id.is_empty() {
            return Err(StatusCode::BAD_REQUEST);
        }
        let user = account(a).await?;
        return groups::roster(&a.db, &user, &q.owner.id, pending).await;
    }
    let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    activity_member_page::roster(&a.db, user, q, pending, sync, game_card).await
}
async fn list(a: Authenticated, Query(q): Query<List>) -> Response {
    let req = MembersRequest {
        owner: MemberOwner {
            kind: q.owner_type,
            id: q.owner_id,
        },
        event_id: q.event_id,
        sub_event_id: q.sub_event_id,
        asset_request_id: q.asset_request_id,
        known_items: None,
        user_ids: None,
    };
    let rows = load_rows(&a, &req, q.pending_only.unwrap_or(false), false).await?;
    Ok(Json(json!(rows)))
}
async fn sync(a: Authenticated, body: Body<MembersRequest>) -> Response {
    let req = body.map_err(|_| StatusCode::BAD_REQUEST)?.0;
    let rows = load_rows(&a, &req, false, true).await?;
    let mut known = req.known_items.unwrap_or_default();
    if req.owner.kind != "community" {
        let mut positions = std::collections::HashMap::new();
        let mut normalized = Vec::new();
        for mut item in known {
            item.id = item.id.trim().to_owned();
            if item.id.is_empty() {
                continue;
            }
            item.revision = item.revision.map(|s| s.trim().to_owned());
            if let Some(&i) = positions.get(&item.id) {
                normalized[i] = item
            } else {
                positions.insert(item.id.clone(), normalized.len());
                normalized.push(item);
            }
        }
        known = normalized;
    }
    Ok(Json(activities_members::sync_roster(rows, &known)))
}
async fn invite(
    State(login): State<Arc<AccountLogin>>,
    a: Authenticated,
    body: Body<MembersRequest>,
) -> Response {
    let req = body.map_err(|_| StatusCode::BAD_REQUEST)?.0;
    if req.owner.kind.trim() == "event" {
        use crate::domain::{
            accounts::service::user_activity_counters::refresh_event_counters,
            events::service::{
                event_invite_notification::notify_invitees,
                event_member_invites::invite_event_members,
            },
        };
        use myscoutee_base::domain::administration::{
            AdminTelemetryEvent, service::admin_telemetry,
        };
        let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
        let uid = user.get_str("userId").unwrap_or_default();
        let id = req.owner.id.trim();
        let result =
            invite_event_members(&a.db, user, id, req.user_ids.as_deref().unwrap_or_default())
                .await?;
        if !result.invited.is_empty() {
            admin_telemetry::record(
                &a.redis,
                a.demo,
                None,
                AdminTelemetryEvent {
                    event_key: "event.member.invited".into(),
                    domain: "events".into(),
                    entity_id: id.into(),
                    actor_user_id: uid.into(),
                    amount: Some(result.invited.len() as i64),
                    ..Default::default()
                },
            )
            .await;
            refresh_event_counters(&a.db, &result.invited)
                .await
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
            notify_invitees(
                &login.roles(a.demo).outbox,
                &result.event,
                &result.invited,
                uid,
            )
            .await?;
        }
        let q = MembersRequest {
            owner: req.owner,
            event_id: None,
            sub_event_id: None,
            asset_request_id: None,
            known_items: None,
            user_ids: None,
        };
        let rows =
            match activity_member_page::roster(&a.db, user, &q, false, false, game_card).await {
                Err(StatusCode::FORBIDDEN) => vec![],
                rows => rows?,
            };
        return Ok(Json(
            json!({"members":rows,"invitedUserIds":result.invited,"rejections":result.rejections,"group":null}),
        ));
    }
    if req.owner.kind != "community" || req.owner.id.is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let user = account(&a).await?;
    groups::invite(
        &a.db,
        &user,
        &req.owner.id,
        req.user_ids.as_deref().ok_or(StatusCode::BAD_REQUEST)?,
        &login.roles(a.demo).outbox,
    )
    .await
    .map(Json)
}

async fn action(
    Extension(payments): Extension<Payments>,
    Extension(state): Extension<ChatState>,
    State(login): State<Arc<AccountLogin>>,
    a: Authenticated,
    body: Body<MemberActionRequest>,
) -> Response {
    let req = body.map_err(|_| StatusCode::BAD_REQUEST)?.0;
    if matches!(
        req.owner.kind.trim(),
        "event" | "group" | "subEvent" | "asset"
    ) {
        return owner_action(&payments, &a, req, &login, state).await;
    }
    if req.owner.kind != "community" || req.owner.id.is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let user = account(&a).await?;
    member_action(
        &a.db,
        &user,
        &req.owner.id,
        &req.target_user_id,
        &req.action,
        &login.roles(a.demo).outbox,
    )
    .await
    .map(Json)
}

async fn owner_action(
    payments: &Payments,
    a: &Authenticated,
    req: MemberActionRequest,
    login: &AccountLogin,
    state: ChatState,
) -> Response {
    use crate::domain::{
        accounts::service::{
            home_user_profile::query_menu_counters,
            user_activity_counters::refresh_event_source_counters,
        },
        affinity::service::affinity_recompute_task::event_members_changed,
        events::service::event_member_actions::apply_event_role,
    };
    use myscoutee_base::domain::administration::{AdminTelemetryEvent, service::admin_telemetry};
    let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    let actor = user.get_str("userId").unwrap_or_default();
    let id = req.owner.id.trim();
    let target = req.target_user_id.trim();
    let kind = req.owner.kind.trim();
    let result = if kind != "event" {
        let (result, owner) = crate::domain::events::service::managed_member_actions::apply(
            &a.db,
            user,
            &req,
            &login.roles(a.demo).outbox,
        )
        .await?;
        if let Some(owner) = owner {
            super::activity_member_replace::record_asset_requests(&a.redis, a.demo, id, &owner)
                .await;
        }
        result
    } else if req.action.trim() == "remove" {
        apply_event_removal(
            payments,
            &login.roles(a.demo).outbox,
            &a.redis,
            &state,
            user,
            id,
            target,
        )
        .await?;
        crate::domain::events::service::event_member_actions::EventActionResult::default()
    } else if req.action.trim() == "accept" {
        use crate::domain::{
            accounts::service::user_activity_counters::refresh_event_counters,
            chat::service::resource_conversation::{post_system_message, sync_main_event_chat},
            events::service::{
                event_invite_notification::{notify_approved, notify_joined},
                event_member_actions::{EventActionResult, approve_event_member},
            },
        };
        match approve_event_member(&a.db, user, id, target).await? {
            None => EventActionResult::default(),
            Some(approval) if approval.expired => {
                refresh_event_counters(&a.db, &[target.into()])
                    .await
                    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
                event_members_changed(&a.db, id, target)
                    .await
                    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
                EventActionResult::default()
            }
            Some(approval) => {
                let outbox = login.roles(a.demo).outbox;
                notify_approved(&outbox, &approval, target, actor).await?;
                if !approval.awaiting_payment {
                    let chat = chats(a, state)?;
                    sync_main_event_chat(&chat, &approval.event, &approval.accepted).await?;
                    post_system_message(
                        &chat,
                        id,
                        &format!("{} joined the event.", approval.member_name),
                        "member-joined",
                    )
                    .await?;
                    notify_joined(&outbox, &approval, target).await?;
                }
                EventActionResult {
                    changed: true,
                    telemetry: Some("event.member.accepted"),
                }
            }
        }
    } else if matches!(req.action.trim(), "disqualify" | "reinstate") {
        use crate::domain::{
            chat::service::resource_conversation::post_system_message,
            events::service::{
                event_invite_notification::notify_event_member_status,
                event_member_actions::{EventActionResult, change_event_member_status},
            },
        };
        let action = req.action.trim();
        if let Some(change) = change_event_member_status(&a.db, user, id, target, action).await? {
            let chat = chats(a, state)?;
            let prefix = format!("{} was {}", change.name, change.description);
            let kind = format!("member-{action}");
            for room in &change.rooms {
                post_system_message(
                    &chat,
                    room,
                    &format!("{prefix} the tournament group."),
                    &kind,
                )
                .await?;
            }
            post_system_message(&chat, id, &format!("{prefix} the event."), &kind).await?;
            notify_event_member_status(&login.roles(a.demo).outbox, &change, target, actor).await?;
            EventActionResult {
                changed: true,
                telemetry: Some(if action == "disqualify" {
                    "event.member.disqualified"
                } else {
                    "event.member.reinstated"
                }),
            }
        } else {
            EventActionResult::default()
        }
    } else {
        apply_event_role(&a.db, id, actor, target, &req.action).await?
    };
    if result.changed {
        if let Some(key) = result.telemetry {
            admin_telemetry::record(
                &a.redis,
                a.demo,
                None,
                AdminTelemetryEvent {
                    event_key: key.into(),
                    domain: kind.into(),
                    entity_id: id.into(),
                    actor_user_id: actor.into(),
                    amount: Some(1),
                    tags: std::collections::BTreeMap::from([(
                        "targetUserId".into(),
                        target.into(),
                    )]),
                    ..Default::default()
                },
            )
            .await;
        }
        if kind == "event" {
            event_members_changed(&a.db, id, "system")
                .await
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
            refresh_event_source_counters(&a.db, id).await?;
        }
    }
    let q = MembersRequest {
        owner: req.owner,
        event_id: req.event_id,
        sub_event_id: req.sub_event_id,
        asset_request_id: req.asset_request_id,
        known_items: None,
        user_ids: None,
    };
    let rows = match activity_member_page::roster(&a.db, user, &q, false, false, game_card).await {
        Err(StatusCode::FORBIDDEN) => vec![],
        rows => rows?,
    };
    let counters = query_menu_counters(&a.db, actor)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(Json(
        json!({"members":rows,"counterOverrides":counters,"group":null}),
    ))
}

pub async fn apply_event_removal(
    payments: &Payments,
    outbox: &myscoutee_base::domain::notifications::Outbox<'_>,
    client: &myscoutee_base::common::redis::Client,
    state: &ChatState,
    user: &Document,
    id: &str,
    target: &str,
) -> Result<bool, StatusCode> {
    use crate::domain::events::service::{event_member_removal, event_participation_tree};
    let result = if user.get_str("userId") == Ok(target) {
        event_participation_tree::suppress_event_participation(outbox.db, user, id, outbox).await?
    } else {
        event_member_removal::remove_managed_event_member(
            outbox.db, user, id, target, payments, outbox,
        )
        .await?
    };
    if let Some(change) = result {
        let applied = change.applied;
        publish_removal(outbox, client, state, user, id, target, change).await?;
        return Ok(applied);
    }
    Ok(false)
}

async fn publish_removal(
    outbox: &myscoutee_base::domain::notifications::Outbox<'_>,
    client: &myscoutee_base::common::redis::Client,
    state: &ChatState,
    user: &Document,
    id: &str,
    target: &str,
    change: crate::domain::events::service::event_member_removal::EventRemoval,
) -> Result<(), StatusCode> {
    use crate::domain::{
        accounts::service::user_activity_counters::{
            refresh_event_counters, refresh_event_source_counters,
        },
        affinity::service::affinity_recompute_task::event_members_changed,
        chat::service::resource_conversation::{post_system_message, sync_main_event_chat},
    };
    use myscoutee_base::domain::administration::{AdminTelemetryEvent, service::admin_telemetry};
    let actor = user.get_str("userId").unwrap_or_default();
    let db = outbox.db;
    if !change.repair {
        admin_telemetry::record(
            client,
            outbox.demo,
            None,
            AdminTelemetryEvent {
                event_key: "event.member.removed".into(),
                domain: if actor == target { "events" } else { "event" }.into(),
                entity_id: id.into(),
                actor_user_id: actor.into(),
                amount: Some(1),
                tags: std::collections::BTreeMap::from([("targetUserId".into(), target.into())]),
                ..Default::default()
            },
        )
        .await;
    }
    for (asset, owner) in change.assets {
        super::activity_member_replace::record_asset_requests(client, outbox.demo, &asset, &owner)
            .await;
    }
    if actor == target {
        if change.promoted.is_empty() {
            refresh_event_counters(db, &[target.into(), change.successor])
                .await
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        } else {
            for source in &change.sources {
                refresh_event_source_counters(db, source).await?;
            }
        }
        if change.repair || change.pending {
            return Ok(());
        }
    } else if change.pending {
        let mut users = change.promoted;
        users.push(target.into());
        refresh_event_counters(db, &users)
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        return Ok(());
    }
    let chat = state.clone().for_profile(db, client, outbox.demo, user);
    let name = &change.change.name;
    for room in change.tournament {
        let room_id = room.event.get_str("sourceId").unwrap_or_default();
        sync_main_event_chat(&chat, &room.event, &room.accepted).await?;
        if room.removed {
            post_system_message(
                &chat,
                room_id,
                &format!("{name} was removed from the tournament group."),
                "member-removed",
            )
            .await?;
        }
    }
    sync_main_event_chat(&chat, &change.change.event, &change.chat_users).await?;
    if change.announce {
        let (message, kind) = if actor == target {
            (format!("{name} left the event."), "member-left")
        } else {
            (
                format!("{name} was removed from the event."),
                "member-removed",
            )
        };
        post_system_message(&chat, id, &message, kind).await?;
    }
    event_members_changed(db, id, actor)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    if actor != target {
        refresh_event_source_counters(db, id).await?;
    }
    Ok(())
}
