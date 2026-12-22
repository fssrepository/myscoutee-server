use crate::domain::payments::service::event_payment_cancellation::Payments;
use crate::domain::{
    accounts::service::user_activity_counters::{refresh_event_counters, stored_event_counters},
    events::service::event_watch::watch_event,
};
use axum::{
    Json, Router,
    extract::Query,
    extract::rejection::JsonRejection,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use myscoutee_base::domain::accounts::{AccountLogin, auth::Authenticated};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

use crate::domain::{
    events::{dto::events_dtos::CheckoutStateChange, service::event_cancellation::EventAction},
    payments::service::{
        event_checkout_basket::update_basket_state,
        event_payment_cancellation::request_participant_cancellation, payment::PaymentError,
    },
};
use axum::{Extension, extract::State};
use myscoutee_base::domain::chat::controller::chats::ChatState;
pub fn routes(login: Arc<AccountLogin>, state: ChatState, payments: Payments) -> Router {
    Router::new()
        .merge(super::activities_event_leaderboard::routes())
        .merge(super::activities_resources::routes())
        .route(
            "/activities/events/mingle/state",
            get(super::activities_mingle::mingle_state),
        )
        .route(
            "/activities/events/mingle/action",
            post(super::activities_mingle::mingle_action),
        )
        .merge(super::activities_event_tournament_groups::routes())
        .route(
            "/activities/events/calendar/export",
            get(super::calendar_export::export_calendar),
        )
        .route("/activities/events/sync", post(sync_event))
        .route("/activities/events/explore", post(explore_events))
        .route("/activities/events/filter", post(filter_events))
        .route("/activities/events", get(|a, q| list_events(a, q, "items")))
        .route(
            "/activities/events/attending",
            get(|a, q| list_events(a, q, "attending")),
        )
        .route(
            "/activities/events/hosting",
            get(|a, q| list_events(a, q, "my-events")),
        )
        .route(
            "/activities/events/invitations",
            get(|a, q| list_events(a, q, "invitations")),
        )
        .route(
            "/activities/events/trash",
            get(|a, q| list_events(a, q, "trash")),
        )
        .route("/activities/events/stage-action", post(stage_action))
        .route("/activities/events/sub-events", post(sub_events))
        .route(
            "/activities/events/detail",
            get(|a, q| event_read(a, q, false)),
        )
        .route(
            "/activities/events/invitation-context",
            get(|a, q| event_read(a, q, true)),
        )
        .route("/activities/events/checkout/slots", post(slots))
        .route(
            "/activities/events/watch",
            post(|a, body| watch(a, body, true)),
        )
        .route(
            "/activities/events/unwatch",
            post(|a, body| watch(a, body, false)),
        )
        .route("/activities/events/take-over", post(take_over))
        .route("/activities/events/publish", post(publish))
        .route("/activities/events/unpublish", post(unpublish))
        .route("/activities/events/restore", post(restore))
        .route(
            "/activities/events/cancel",
            post(|login, state, a, payments, body| leave(login, state, a, payments, body, true)),
        )
        .route(
            "/activities/events/trash",
            post(|login, state, a, payments, body| leave(login, state, a, payments, body, false)),
        )
        .layer(Extension(payments))
        .layer(Extension(state))
        .with_state(login)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EventActionRequest {
    source_id: String,
}

async fn watch(
    a: Authenticated,
    body: Result<Json<EventActionRequest>, JsonRejection>,
    enable: bool,
) -> Result<Json<Value>, StatusCode> {
    let req = body.map_err(|_| StatusCode::BAD_REQUEST)?.0;
    let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    let uid = user
        .get_str("userId")
        .map_err(|_| StatusCode::UNAUTHORIZED)?
        .trim();
    let id = req.source_id.trim();
    let result = watch_event(&a.db, user, id, enable).await?;
    if result.changed {
        refresh_event_counters(&a.db, &[uid.to_owned()])
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    }
    let counters = stored_event_counters(&a.db, uid)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(Json(
        json!({"sourceId":id,"watched":result.watched,"changed":result.changed,"eventCounters":counters}),
    ))
}

use crate::domain::{
    events::{
        dto::events_dtos::CheckoutSlotsQuery,
        service::event_checkout_slots::{checkout_parent, checkout_slots},
    },
    payments::service::event_checkout_basket::{active_reservations, load_basket},
};
async fn slots(
    a: Authenticated,
    body: Result<Json<CheckoutSlotsQuery>, JsonRejection>,
) -> Result<Response, StatusCode> {
    let q = body.map_err(|_| StatusCode::BAD_REQUEST)?.0;
    let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    let uid = user
        .get_str("userId")
        .map_err(|_| StatusCode::UNAUTHORIZED)?
        .trim();
    let unavailable = |_| StatusCode::SERVICE_UNAVAILABLE;
    let Some((parent, id)) = checkout_parent(&a.db, user, &q.event_id)
        .await
        .map_err(unavailable)?
    else {
        return Ok(StatusCode::OK.into_response());
    };
    let basket = load_basket(&a.db, uid, &id).await.map_err(unavailable)?;
    let reservations = active_reservations(&a.db, &id).await.map_err(unavailable)?;
    let result = checkout_slots(&a.db, &parent, id, uid, q, basket, reservations)
        .await
        .map_err(unavailable)?;
    Ok(Json(result).into_response())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LifecycleRequest {
    remove_membership_only: Option<bool>,
    source_id: Option<String>,
    slot_source_id: Option<String>,
    checkout_session_id: Option<String>,
    payment_session_id: Option<String>,
    checkout_state: Option<String>,
    checkout_result_state: Option<String>,
}
async fn leave(
    State(login): State<Arc<AccountLogin>>,
    Extension(state): Extension<ChatState>,
    a: Authenticated,
    Extension(payments): Extension<Payments>,
    body: Result<Json<LifecycleRequest>, JsonRejection>,
    cancel: bool,
) -> Result<Response, PaymentError> {
    let Json(req) = body.map_err(|_| StatusCode::BAD_REQUEST)?;
    let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    let id = req.source_id.as_deref().unwrap_or_default().trim();
    let Some(plan) = EventAction::prepare(&a.db, user, id).await? else {
        return Ok(StatusCode::OK.into_response());
    };
    let outbox = login.roles(a.demo).outbox;
    if cancel {
        if let Some(result) = plan.cancel_as_organizer(&a.db, user, a.demo).await? {
            return Ok(Json(result).into_response());
        }
        request_participant_cancellation(&outbox, id, &plan.actor).await?;
    } else if plan.admin && req.remove_membership_only != Some(true) {
        let result = plan
            .trash_as_organizer(
                &a.db,
                user,
                a.demo,
                req.slot_source_id.as_deref().unwrap_or_default().trim(),
            )
            .await?;
        return Ok(Json(result).into_response());
    }
    let changed = super::activities_members::apply_event_removal(
        &payments,
        &outbox,
        &a.redis,
        &state,
        user,
        id,
        &plan.actor,
    )
    .await?;
    let session = req
        .checkout_session_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(req.payment_session_id.as_deref())
        .unwrap_or_default()
        .trim();
    if let Some(checkout) = req
        .checkout_state
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && (changed || plan.can_clear_reservation())
    {
        update_basket_state(
            &a.db,
            user,
            &CheckoutStateChange {
                source_id: Some(id.into()),
                checkout_state: Some(checkout.into()),
                result_state: Some(
                    req.checkout_result_state
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("deleted")
                        .into(),
                ),
                checkout_session_id: Some(session.into()),
            },
        )
        .await?;
    }
    let result = plan
        .leave_result(
            &a.db,
            req.slot_source_id.as_deref().unwrap_or_default().trim(),
            session,
            changed,
            cancel,
        )
        .await?;
    Ok(Json(result).into_response())
}

async fn restore(
    Extension(state): Extension<ChatState>,
    a: Authenticated,
    body: Result<Json<LifecycleRequest>, JsonRejection>,
) -> Result<Response, StatusCode> {
    use crate::domain::{
        affinity::service::affinity_recompute_task::event_members_changed,
        chat::service::resource_conversation::{post_system_message, sync_main_event_chat},
    };
    use myscoutee_base::domain::chat::controller::chats::chats;
    let Json(req) = body.map_err(|_| StatusCode::BAD_REQUEST)?;
    let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    let id = req.source_id.as_deref().unwrap_or_default().trim();
    let Some(plan) = EventAction::prepare(&a.db, user, id).await? else {
        return Ok(StatusCode::OK.into_response());
    };
    let (result, joined) = plan.restore(&a.db, user).await?;
    if !plan.admin && result["changed"] == true {
        refresh_event_counters(&a.db, std::slice::from_ref(&plan.actor))
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    }
    if let Some(joined) = joined {
        event_members_changed(&a.db, id, &plan.actor)
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        let chat = chats(&a, state)?;
        sync_main_event_chat(&chat, &joined.event, &joined.accepted).await?;
        if !joined.member_name.is_empty() {
            post_system_message(
                &chat,
                id,
                &format!("{} joined the event.", joined.member_name),
                "member-joined",
            )
            .await?;
        }
    }
    Ok(Json(result).into_response())
}

async fn unpublish(
    a: Authenticated,
    body: Result<Json<LifecycleRequest>, JsonRejection>,
) -> Result<Json<Value>, StatusCode> {
    let Json(req) = body.map_err(|_| StatusCode::BAD_REQUEST)?;
    let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    let id = req.source_id.as_deref().unwrap_or_default().trim();
    let plan = EventAction::prepare(&a.db, user, id)
        .await?
        .ok_or(StatusCode::FORBIDDEN)?;
    Ok(Json(plan.unpublish(&a.db, user).await?))
}

async fn publish(
    State(login): State<Arc<AccountLogin>>,
    Extension(state): Extension<ChatState>,
    a: Authenticated,
    body: Result<Json<LifecycleRequest>, JsonRejection>,
) -> Result<Json<Value>, StatusCode> {
    use crate::domain::{
        content::service::content_moderation::register_event,
        events::service::event_ownership::stored_status,
    };
    use myscoutee_base::domain::administration::{AdminTelemetryEvent, service::admin_telemetry};
    let Json(req) = body.map_err(|_| StatusCode::BAD_REQUEST)?;
    let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    let id = req.source_id.as_deref().unwrap_or_default().trim();
    let plan = EventAction::prepare(&a.db, user, id)
        .await?
        .ok_or(StatusCode::FORBIDDEN)?;
    let outbox = login.roles(a.demo).outbox;
    if let Some(result) = plan.prepare_publication(&a.db, user, &outbox).await? {
        return Ok(Json(result));
    }
    let changed = stored_status(&plan.event) != "A";
    plan.save_publication(&a.db, changed).await?;
    if plan.ensure_creator_admin(&a.db).await? {
        admin_telemetry::record(
            &a.redis,
            a.demo,
            None,
            AdminTelemetryEvent {
                event_key: "event.members.changed".into(),
                domain: "event".into(),
                entity_id: id.into(),
                actor_user_id: plan.actor.clone(),
                amount: Some(1),
                ..Default::default()
            },
        )
        .await;
    }
    if plan.event.get_bool("generated") != Ok(true) {
        register_event(&a.db, &plan.event).await?;
    }
    if changed {
        deliver_publication(&a, state, &plan, &outbox).await?;
    }
    Ok(Json(
        plan.publication_result(&a.db, "publish", changed).await?,
    ))
}

async fn deliver_publication(
    a: &Authenticated,
    state: ChatState,
    plan: &EventAction,
    outbox: &myscoutee_base::domain::notifications::Outbox<'_>,
) -> Result<(), StatusCode> {
    use crate::domain::{
        chat::service::resource_conversation::sync_published_main_event_chat,
        email::service::scheduled_message_task::schedule_watchlist_change,
        events::service::{
            event_invite_notification::notify_tournament_start_review,
            event_join::{join_event_record, join_snapshot},
            event_watch::watchlist_audience,
        },
    };
    use myscoutee_base::domain::{accounts::profile_strings, chat::controller::chats::chats};
    let id = &plan.id;
    let storage = StatusCode::SERVICE_UNAVAILABLE;
    let event = join_event_record(&a.db, id, false).await?.ok_or(storage)?;
    if event.get("workspaceGroupId") != plan.event.get("workspaceGroupId") {
        return Err(storage);
    }
    let snapshot = join_snapshot(&a.db, id).await?;
    let mut created = Vec::new();
    if event.get_bool("generated") != Ok(true) {
        let accepted = profile_strings(&snapshot, "acceptedMemberUserIds");
        if accepted.is_empty() {
            return Err(storage);
        }
        let chat = chats(a, state)?;
        created = sync_published_main_event_chat(&chat, &event, &accepted).await?;
    }
    plan.update_chat_status(&a.db, "A")
        .await
        .map_err(|_| storage)?;
    if created.contains(&plan.actor) {
        plan.notify_pending_invitees(outbox, &event).await?;
    }
    let watchers = watchlist_audience(&a.db, &event, &snapshot, &plan.actor).await?;
    schedule_watchlist_change(
        &a.db,
        id,
        event.get_str("title").unwrap_or_default(),
        &plan.actor,
        &watchers,
        &["modified".to_owned()],
    )
    .await
    .map_err(|_| storage)?;
    plan.deliver_lifecycle(&a.db).await?;
    notify_tournament_start_review(outbox, &event, &snapshot, &plan.actor).await?;
    if event.get_bool("autoInviter") == Ok(true)
        && crate::domain::events::service::event_ownership::stored_status(&event) == "A"
    {
        crate::domain::events::service::event_scheduler::generate_priority_plans(
            outbox,
            &a.redis,
            mongodb::bson::doc! {"sourceId":id,"workspaceGroupId":event.get("workspaceGroupId")},
        )
        .await?;
    }
    Ok(())
}

async fn take_over(
    a: Authenticated,
    body: Result<Json<LifecycleRequest>, JsonRejection>,
) -> Result<StatusCode, StatusCode> {
    let Json(req) = body.map_err(|_| StatusCode::BAD_REQUEST)?;
    let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    let id = req.source_id.as_deref().unwrap_or_default().trim();
    let plan = EventAction::prepare(&a.db, user, id)
        .await?
        .ok_or(StatusCode::FORBIDDEN)?;
    plan.take_over(&a.db, user).await?;
    Ok(StatusCode::OK)
}

#[derive(Deserialize)]
struct EventListQuery {
    #[serde(rename = "userId")]
    _user_id: String,
    limit: Option<i32>,
    cursor: Option<String>,
}
async fn explore_events(
    a: Authenticated,
    body: Result<Json<crate::domain::events::dto::events_dtos::EventsExploreQuery>, JsonRejection>,
) -> Result<Json<Value>, StatusCode> {
    let q = body.map_err(|_| StatusCode::BAD_REQUEST)?.0;
    let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    super::super::service::activity_event_lists::explore_events(&a.db, user, &q)
        .await
        .map(Json)
}

async fn filter_events(
    a: Authenticated,
    body: Result<Json<crate::domain::events::dto::events_dtos::EventsFilterRequest>, JsonRejection>,
) -> Result<Json<Value>, StatusCode> {
    let q = body.map_err(|_| StatusCode::BAD_REQUEST)?.0;
    let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    let uid = user
        .get_str("userId")
        .map_err(|_| StatusCode::UNAUTHORIZED)?;
    let mut page = super::super::service::activity_event_lists::filter_events(&a.db, user, &q)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    page["eventCounters"] = stored_event_counters(&a.db, uid)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(Json(page))
}

async fn list_events(
    a: Authenticated,
    Query(q): Query<EventListQuery>,
    kind: &str,
) -> Result<Json<Value>, StatusCode> {
    let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    super::super::service::activity_event_lists::list_events(
        &a.db,
        user,
        kind,
        q.limit,
        q.cursor.as_deref().unwrap_or_default(),
    )
    .await
    .map(Json)
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}

#[derive(Deserialize)]
struct EventQuery {
    #[serde(rename = "userId")]
    _user_id: String,
    #[serde(rename = "eventId")]
    event_id: String,
}

async fn event_read(
    a: Authenticated,
    Query(q): Query<EventQuery>,
    invitation: bool,
) -> Result<Response, StatusCode> {
    use crate::domain::{
        accounts::service::home_user_profile::game_card,
        events::{
            dto::activity_members_dtos::{MemberOwner, MembersRequest},
            service::{activities_events::load_event_detail, activity_member_page::roster},
        },
        payments::service::event_checkout_pricing::invitation_pricing,
    };
    let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    let Some(record) = load_event_detail(&a.db, user, &q.event_id)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
    else {
        return if invitation {
            Ok(StatusCode::OK.into_response())
        } else {
            Err(StatusCode::NOT_FOUND)
        };
    };
    if !invitation {
        return Ok(Json(record).into_response());
    }
    let req = MembersRequest {
        owner: MemberOwner {
            kind: "event".into(),
            id: record.id.clone(),
        },
        event_id: None,
        sub_event_id: None,
        asset_request_id: None,
        known_items: None,
        user_ids: None,
    };
    let members = match roster(&a.db, user, &req, false, false, game_card).await {
        Err(StatusCode::FORBIDDEN) => vec![],
        other => other?,
    };
    let uid = user
        .get_str("userId")
        .map_err(|_| StatusCode::UNAUTHORIZED)?
        .trim();
    let basket = load_basket(&a.db, uid, &record.id)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let offer = invitation_pricing(&a.db, &record.id, uid).await?;
    Ok(Json(
        json!({"record":record,"members":members,"checkoutBasket":basket,"vipPricingOffer":offer}),
    )
    .into_response())
}

async fn sub_events(
    a: Authenticated,
    body: Result<Json<crate::domain::events::dto::events_dtos::EventSubEventsQuery>, JsonRejection>,
) -> Result<Response, StatusCode> {
    let q = body.map_err(|_| StatusCode::BAD_REQUEST)?.0;
    let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    Ok(
        match crate::domain::events::service::activities_events::load_sub_events(&a.db, user, q)
            .await?
        {
            Some(page) => Json(page).into_response(),
            None => StatusCode::OK.into_response(),
        },
    )
}

async fn stage_action(
    State(login): State<Arc<AccountLogin>>,
    Extension(state): Extension<ChatState>,
    a: Authenticated,
    body: Result<
        Json<crate::domain::events::dto::events_dtos::EventStageActionRequest>,
        JsonRejection,
    >,
) -> Result<Response, StatusCode> {
    use crate::domain::{
        chat::service::resource_conversation::post_system_message,
        events::service::{
            event_scheduler_groups::generate_random_plans, event_stage_action::StageChange,
        },
    };
    use myscoutee_base::domain::{
        administration::{AdminTelemetryEvent, service::admin_telemetry},
        chat::controller::chats::chats,
    };
    let Json(req) = body.map_err(|_| StatusCode::BAD_REQUEST)?;
    let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    let Some(mut change) = StageChange::prepare(&a.db, user, &req).await? else {
        return Ok(StatusCode::OK.into_response());
    };
    if !change.allowed {
        return Ok(Json(change.result()).into_response());
    }
    change.save(&a.db).await?;
    let mut d = change.delivery(&a.db, user).await?;
    let chat = chats(&a, state)?;
    let outbox = login.roles(a.demo).outbox;
    if d.action == "start-tournament" {
        let filter = mongodb::bson::doc! {"sourceId":&change.owner,"workspaceGroupId":user.get("workspaceGroupId")};
        d.messages
            .extend(generate_random_plans(&chat, filter, true).await?);
    }
    d.notify(&outbox).await?;
    post_system_message(&chat, &d.event_id, &d.chat, &d.action).await?;
    admin_telemetry::record(
        &a.redis,
        a.demo,
        None,
        AdminTelemetryEvent {
            event_key: "event.stage.action".into(),
            domain: "events".into(),
            entity_id: d.event_id,
            actor_user_id: d.actor,
            amount: Some(1),
            tags: [
                ("action".into(), d.action),
                ("stageStatus".into(), d.status),
                ("stageId".into(), d.stage_id),
            ]
            .into(),
            ..Default::default()
        },
    )
    .await;
    Ok(Json(change.result()).into_response())
}

async fn sync_event(
    State(login): State<Arc<AccountLogin>>,
    a: Authenticated,
    body: Result<
        Json<Option<crate::domain::events::dto::events_dtos::EventSyncRequest>>,
        JsonRejection,
    >,
) -> Result<Response, StatusCode> {
    let Some(q) = body.map_err(|_| StatusCode::BAD_REQUEST)?.0 else {
        return Ok(StatusCode::OK.into_response());
    };
    let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    let outbox = login.roles(a.demo).outbox;
    let result =
        super::super::service::event_sync::sync_event(&a.db, user, &a.redis, a.demo, &outbox, &q)
            .await?;
    Ok(match result {
        Some(event) => Json(event).into_response(),
        None => StatusCode::OK.into_response(),
    })
}
